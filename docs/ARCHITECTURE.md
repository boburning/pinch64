# Architecture

This guide owns machine and host contracts and describes the modeled profiles.
The [decision register](DECISIONS.md) records accepted choices, the
[implementation plan](IMPLEMENTATION_PLAN.md) defines milestone scope, and
[testing](TESTING.md) defines evidence for a claim.

| Question | Start here |
| --- | --- |
| What does each component own? | [Machine and adapter boundaries](#ownership), [tradeoff priorities](#engineering-tradeoffs), [limits and change boundaries](#limits-and-change-boundaries) |
| What constitutes guest state and time? | [Canonical state and guest time](#canonical-state-and-guest-time), [observation contract](#investigation-and-evidence) |
| What does a modeled device or CPU profile do? | [Modeled profile index](#modeled-machine-profiles) |
| How do execution engines share one machine? | [Memory, code and execution](#memory-code-and-execution), [code lifetime](#shared-compiler-and-code-lifetime), [native services](#native-specialization-and-services) |
| How do rendering and saves survive interruption? | [Graphics, restore and persistence](#graphics-restore-and-persistence), [cartridge snapshot](#direct-cartridge-snapshot) |
| How are runtime settings resolved? | [Hardware configuration](#automatic-hardware-configuration), [effective settings](#authority-and-effective-settings) |

## Product and host boundary

Pinch64 runs ordinary supported N64 cartridge images through one instance-owned Rust machine. Native compilation accelerates that machine; normal play does not require a decompilation, a recovered function map, or a separately compiled game port. Arbitrary RSP microcode runs through the modeled processor and device interfaces.

[D29](DECISIONS.md#d29-delivery-boundaries) extends this foundation into increasingly
automatic preparation and native execution from original ROMs. Shared program
knowledge, diagnostics, tests and suitable application services should improve
both ordinary execution and native research. [D30](DECISIONS.md#d30-delivery-boundaries)
permits a [prepared native runtime](#prepared-native-runtime) with a declared
execution contract, including reuse of established translator and service
components. It need not share the ordinary machine's live layout, helper boundary
or scheduler. The machine-equivalence requirements below govern ordinary engines
and substitutions claiming that contract; a separate runtime must qualify its
own behavior and features. Ownership, code lifetime, user-data protection,
offline operation and honest evidence apply to both. This direction selects a
research priority, not a second production engine or a game-support claim.
[D34](DECISIONS.md#d34-delivery-boundaries) separately adopts the base runtime for the first beta.

Windows and Linux remain the first complete standalone targets, alongside a first-class libretro core and headless tools. Routine work can use applicable native execution evidence from capable authorized local/cloud runners without access to the owner's PC. The PC remains the current hardware-specific product/performance reference; qualify each actual OS/backend configuration separately under the [host policy](TESTING.md#current-host-verification-scope). Preserve ARM64/Android portability early through suitable design, cross-builds and execution checks; additional product-device qualification is optional for now and complete Android product qualification remains later work. Unverified hosts do not block the qualified PC path. Initial host scope is 64-bit. macOS, 64DD, netplay, additional systems, and broader enhancements remain expansion work.

## Engineering tradeoffs

D23 establishes one high-fidelity guest contract, which the exact machine keeps. [D34](DECISIONS.md#d34-delivery-boundaries) gives the base runtime its own coarser timing and makes it the first beta's standalone default once its conditions are met. [D32](DECISIONS.md#d32-delivery-boundaries) fixes the first PC beta at native 1× by default, with one optional 2× launch choice in the standalone player and no Auto quality mode or learned hints; D22/D23 govern the later controller. Aim for sustained intended **1× guest speed at qualified native resolution** within the declared workload/host scope. Retain native RDP/VI appearance features by default; stylistic changes are explicit preferences. This is an engineering target, not a claim of complete accuracy, universal compatibility, or measured performance. The [development targets](TESTING.md#development-targets-and-release-qualification) identify the initial hosts and the separate evidence needed for public support claims.

Preserving user data, safe execution/code lifetime, accepted guest behavior, canonical state/time/memory visibility, honest evidence, and the existing offline/privacy/zero-spending limits are constraints. Within them, prioritize sustained intended speed and healthy audio with stable delivery, bounded added latency, and reasonable resource/power costs. When the later controller is enabled, Auto may spend measured headroom on permitted optional quality within those budgets and user bounds; minimizing every resource cost is not a prerequisite to quality improvement. Favor the least complex, diagnosable implementation that meets those outcomes. Extra unpaced throughput matters when it buys usable headroom, efficiency, support for more modest hosts, enhancements, or deliberate fast-forward; a small benchmark gain alone does not justify large maintenance costs.

Classify a material choice as an equivalent implementation optimization, a host resource/presentation tradeoff, an optional enhancement, an explicit approximation/temporary exception, or a product-scope change. A known semantic regression for speed must be repaired, rejected, or confined by a valid guard before its effects occur. Never silently weaken an expectation or claim. Incomplete or uncertain behavior stays a scoped limitation; prioritize it by user impact and architectural risk while continuing independent work. Prefer a shared hardware fix to a game exception. Any exception needs a reliable narrow trigger, evidence, consequences, regression coverage, and a removal/reconsideration condition, as specified in the [shared launch contract](#automatic-hardware-configuration).

| Area | Accepted default and tradeoff rule |
| --- | --- |
| Timing and execution | Use event-driven resumable execution and safe batching; add finer timing where observations require it. Keep a straightforward reference path for diagnosis and missing optimized coverage under the same contract, without a normal user-facing accuracy/backend choice. The base runtime of [D34](DECISIONS.md#d34-delivery-boundaries) has its own timing, and the player has no setting for it either. Reference agreement alone is not hardware proof. |
| Graphics | Start with paraLLEl-RDP's native RDP/VI behavior and existing shaders; qualify inherited limitations. Prioritize material gameplay, guest-memory and restore failures. An obscure gap alone does not mandate a replacement renderer. Reuse asynchronous specialization and its valid general shader fallback; never skip required drawing to conceal compilation stalls. |
| Audio and latency | Choose the smallest reliably sustainable output buffering and queue margins, with measured stability margin. A modest buffer increase is preferable to recurring gaps. Minimize avoidable host input/presentation delay while preserving guest timing and frontend ownership. Host resampling remains separate from guest audio generation. |
| Startup and stalls | Reach usable output promptly through demand work and bounded useful preparation. Include cold launches, first-use and recurring stalls, and paced delivery tails in decisions; average unpaced throughput is insufficient. Whole-game preparation is never mandatory for ordinary play. |
| Memory and caches | Use bounded disposable caches sized from host/workload evidence. Moderate extra memory can justify itself by avoiding meaningful stalls; eviction must preserve lifetime safety. Persistent compiled caches are optional, versioned and rebuildable; deleting them must preserve ordinary play and compatible snapshots. No universal memory cap is invented before baselines. |
| Power and heat | Pace ordinary play and measure sustained behavior within the current PC scope. Warmed-up handheld qualification belongs to a later claim for that host and does not gate PC delivery. Reduce optional quality or background preparation when useful; preserve guest clocks and platform thermal protection. Do not treat a short burst as sustained capacity. |
| Saves and restore | Data safety takes priority over speed. Capture complete modeled state and unfinished operations, test continuation, and rebuild host objects/caches. Version pre-release snapshots and clearly reject incompatible ones; perpetual pre-release snapshot compatibility is not required. The Slint player offers opt-in rewind; runahead remains later opt-in work; runahead defaults off. |
| Later Auto quality controller | M6-27 owns the later controller under D32. Ordinary quality preferences share the guest-fidelity contract. Start new/unqualified devices conservatively using qualified native settings; raise optional quality only within measured headroom and user bounds, with slower recovery. Native fidelity takes priority over upscale. Backend capabilities, output goals, resources and user intent set eligible scales, without a universal 2×/4× ceiling. Live scaling requires state/history/lifetime and change/rollback qualification; startup-only selection is valid for that later scope. Explain an unreachable target when no safe adjustment helps. Behavior-changing enhancements need a separate decision. |
| Acceleration and ownership | Compile RSP blocks with Cranelift. D21 stages ordinary-machine compilation and code lifetime ahead of its optional reuse/preparation. D29 shares useful analysis and discovery; D30 permits established translator/runtime components under a separately declared contract without a production-JIT speedup prerequisite. Extra production engines or optimization tiers need measured benefit and an adoption decision. D18 keeps paraLLEl-RSP as a comparator while arbitrary-microcode execution remains supported. Capability-specific SIMD and bounded justified unsafe/FFI are allowed. Share semantics across hosts; host implementations may differ. Asynchronous host/compiler work may proceed within ownership contracts; parallel guest CPU/RSP execution remains a later measured equivalence experiment. |
| Complexity and diagnosis | Prefer removing redundant work, improving locality, safe batching, guarded reuse/specialization, and useful host capabilities before larger mechanisms. This is a heuristic, not a mandatory checklist. Start with clear ownership and justified copies; remove measured expensive copies safely. Use concrete modules, meaningful narrow wrappers, mature dependencies, ordinary CLI diagnostics and opt-in bounded traces. A localized complex optimization can earn its cost through evidence. |

The [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs) defines proportional evidence and decision authority. D23 adds no work package; D21/D22 mechanism ordering and focused validation still apply within each host scope. Its [current host policy](TESTING.md#current-host-verification-scope) replaces earlier cross-host milestone gates: PC-qualified behavior can advance while other-host qualification stays pending.

## Ownership

These are ownership boundaries for the ordinary machine and its product adapters,
not a mandate for one crate per row. Start with a small workspace and split crates
when dependencies or deployment justify it. A D30 separate runtime declares its
execution owners explicitly and shares the product services it can qualify;
adapters do not acquire their own competing execution or save owners.

| Component | Owns | Boundary |
| --- | --- | --- |
| Machine | Canonical state, guest time, bus/device coordination, cartridge state, execution orchestration, timestamped guest output | No windows, host sleeps or swapchains. Compiled caches, when enabled, are derived host state and excluded from snapshots |
| CPU execution | Decode, reference semantics, [integer IR](#implemented-cpu-ir) and [fast engine](#fast-engine) | [Prepared code](#prepared-native-runtime) is a separate research path. Keep the machine's memory and observation contract |
| RSP execution | Scalar/vector semantics, accumulators/flags, local memory, DMA/status and execution progress | Retains distinct semantics; no required per-game graphics/audio substitute |
| Program information | Per-machine [observations](#research-inputs-and-prepared-code) and [offline preparation](../crates/pinch64-program/src/lib.rs) | Optional inputs with provenance. No second execution or compatibility owner |
| Native specialization and services, planned | Qualified equivalents and explicit resumable service work | Shared-machine use requires ordinary guest continuation; other sessions need a separate contract |
| RDP/VI integration | paraLLEl-RDP integration, rendering/scanout state and required state materialization | Host GPU completion does not define guest time |
| Host runtime | Shared launch resolution, work queues, compilation jobs, resource lifetime, output delivery and adaptive-quality policy | No second guest scheduler or compatibility model |
| Desktop/Android adapters | Files/storage, input, audio devices, presentation, lifecycle and user settings | No fork of CPU/RSP or machine behavior |
| Libretro adapter | C ABI, callbacks, capability negotiation, frontend synchronization and serialization | Respects frontend pacing, graphics and save ownership |
| Developer tools | Diagnostics, observations, comparison, replay and measurements | Inspection does not alter guest behavior |

Keep reference CPU/RSP diagnostic builds independent of compiler, Vulkan and GUI dependencies. A full-machine case requiring RDP results still needs a valid renderer. Use concrete modules and narrow state access; add traits at actual substitution boundaries. Proposed interface names in the full plan are explanatory, not a stable public ABI.

Pinch64 owns N64 semantics, program discovery, scheduling, instruction visibility
and code lifetime. Continue using mature compiler and rendering components under
their existing owners. CPU and RSP may share compilation, allocation and diagnostic
machinery while retaining their distinct instructions, clocks, memories and vector
state. A native service need not fit a universal instruction IR to reuse useful
contracts. Add interfaces when a diagnostic, compiler or service consumes them.

The core, shared host library, network room library, headless binary and
desktop binary forbid unsafe Rust in first-party production code. JNI, libretro and the renderer own their
foreign interfaces. The desktop [player service](../crates/pinch64-player/README.md)
also owns [SDL audio calls](../crates/pinch64-player/src/audio.rs), including
detaching the playback callback before its Rust state can be dropped.
Document the safety obligations of interfaces still present.
Integration tests may exercise a foreign interface directly when that is the
boundary being verified.

[Offline program preparation](../crates/pinch64-program/src/lib.rs) consumes
records from the machine. It validates maps, attributes code and emits
[candidate plans](../tools/bench/README.md#write-a-native-function-plan).
A map describes observations and inferences. The native runner checks live
instruction words before using a translation. Headless tests and the
[program command](DEVELOPMENT.md#program-and-evidence-tools) share the
library. It has no emulator or compiler dependency, and ordinary builds
do not link the developer commands.

The opt-in research library owns the C boundaries for the
[CPU](../research/pinch64-hybrid/src/ffi.rs) and
[RSP](../research/pinch64-hybrid/src/rsp/ffi.rs). Each request borrows one
machine's registers and memory. Only checked translations enter the CPU's
private page table. The RSP entry checks host SIMD support and IMEM offsets
before running live words. The [research cartridge](../tools/bench/README.md#check-prepared-rsp-code-in-a-cartridge)
may hold one host-supplied region. It borrows the same banks, checks all
of IMEM before entry and returns the retired count to the existing scheduler.
Prepared code stays outside snapshots. The headless binary retains its
unsafe-code prohibition.

Keep OS-specific files, executable-memory APIs, windows, audio and graphics in the
owning host integration. Default distributables must not silently inherit the
development CPU's instruction set; capability-specific code needs an explicit
supported target or runtime check and a qualified baseline. Use the
[portable development workflow](DEVELOPMENT.md#portable-local-and-cloud-development)
without speculative abstractions for every future host.

### Shared interfaces

Give each shared behavior one authoritative definition under its
[owner](#ownership). Agree with affected consumers on inputs, observable
outputs and side effects, relevant ordering, failures and compatibility.
Reference the same guide section or versioned format on both sides. Keep
internal representations and tuning choices local. When the agreement
changes, identify affected callers and persisted data and how they remain
usable, migrate or fail explicitly.

For example, the [desktop control protocol](../crates/pinch64-desktop/README.md#agent-control)
owns the capabilities advertised at startup. The four-port diagnostic decides
which it needs. Ordinary input observation can run without save digests,
while a cold return requires them. [Verify both sides](TESTING.md#check-the-changed-and-preserved-behavior)
at the boundary they share.

## Standalone UI and presentation

Under [D13](DECISIONS.md#d13-frontend-delivery-boundaries),
[`pinch64-player`](../crates/pinch64-player/README.md) owns application
commands, observations, lifecycle and recovery.
[`pinch64-slint`](../crates/pinch64-slint/README.md) owns the executable,
compiled UI, view models, input and dialog integration, and presentation.
The service can build and run its tests independently of Slint. Generated
UI types, native handles and display strings stay out of the guest machine
and durable state. Headless and libretro retain separate entry points.

[`pinch64-room`](../crates/pinch64-room/src/lib.rs) owns the network link of a
[private room](MULTIPLAYER.md#two-player-rooms): setup, encryption, both
players' controller entries and what happens when one leaves. It knows
session contracts and controller states, never a machine, and nothing in the
core or `pinch64-host` depends on it. The caller runs the machine and paces
it: the [player service](../crates/pinch64-player/README.md#rooms) in real
time, and the headless `room` feature with scripts.

Use typed requests and observations across the narrow UI boundary. Distinguish
accepted from completed operations and preserve session/resource identity so
obsolete replies cannot modify a replacement session. Bound/coalesce optional
UI notifications; do not route guest instructions, PCM or per-frame pixel data
through a serialized UI command channel. Reuse the [session and agent-control
contracts](AGENT_TESTING.md#session-control-and-observations) instead of a second UI-only command/state model. A new
external protocol or universal frontend abstraction is not required.

Emulation scheduling and audio timing remain independent of UI/render
callbacks. Give the standalone integration one explicit owner for its window,
application event loop and presentation resources. Reuse SDL input/audio where
qualified, with explicit event pumping, thread and focus rules; do not run
competing window/swapchain or pacing owners. UI overlays, modal interactions
and controller navigation must obey the same session pause/input policy.

Slint owns the main-thread window and event loop. The
[desktop adapter](../crates/pinch64-slint/src/app.rs) submits work to the
[player](../crates/pinch64-player/src/player.rs), observes results and
projects the active session onto the window. A worker owns emulation.
Preserve SDL thread affinity. Keep physical gameplay keys separate from
logical shortcuts and text. Enforce modal and held-input rules in Rust.
Wait for required writes before quitting the event loop. A failed save
can return the player to Pause. Finish the session worker and join the
picture reader before exiting. Neither needs another event-loop turn.

The [presenter](../crates/pinch64-slint/src/video.rs) copies the guest
colors into an opaque RGBA image. See the
[Slint contract](SLINT_MIGRATION.md#3-slint-specific-implementation-contract)
for backend initialization, dialog lifetime and bounded notifications.
Native image sharing requires separate qualification.

Negotiate the renderer's instance/device/queue requirements before resource
creation, including required presentation extensions and synchronization.
Keep native graphics handles, image layouts, thread affinity and destruction
order inside the presentation boundary. Borrowed images remain alive until
their consumers finish. Scene-graph invalidation, hide/minimize, fullscreen,
surface/device loss and recreation must retire or detach obsolete work before
replacement resources are used. Apply the existing generation and persistence
contracts; surface loss does not itself reset guest state or grant a second
save writer. Presentation may still be affected by UI contention and must be
measured rather than assumed independent.

Use shared Rust/Slint components with platform-appropriate desktop/Android layouts.
Keep Android grants, lifecycle and native services with their platform owner.
The existing diagnostic shell need not be rewritten before useful core work.
Qualify actual Android behavior under its release scope; do not infer it from
desktop success or remove a working path before its replacement is verified.

## Enhancement ownership

D28 and the [enhancement roadmap](ENHANCEMENTS.md) stage optional capabilities
through the existing renderer, session, input and progress owners. Describe
internal resolution, output geometry/filtering and replacement assets as
separate capabilities with actual supported values, application boundaries,
effective state and unavailable reasons. The UI requests shared operations;
it cannot infer renderer support or create another configuration authority.

Host-only presentation stays outside canonical guest state and does not create
a different ordinary-save owner. Keep native guest-visible graphics results
authoritative and qualify enhanced image history through resource/scale changes.
If an enhancement affects guest-visible data, treat it as guest-affecting even
when its purpose is visual. D22 only adjusts qualified host controls within user
intent; guest clocks, game patches and cheats remain outside Auto.

M6-20 can consume verified object, matrix or camera information from the shared
program-information path. Scope its validity to the loaded code and scene;
reset or reconstruct visual history after overlay/scene changes, camera cuts
and restore. Preserve native framebuffer, depth and hidden-state feedback.
Presentation interpolation does not establish a higher simulation rate.
Widescreen that changes camera or culling behavior follows M6-25's explicit
game-modification contract.

M6-19 owns file-based patch preparation; M6-25 owns revision-qualified game
modifications and runtime cheats. Keep content, active guest-affecting recipes,
visual assets and host preferences distinct. Reuse existing mutation,
instruction-visibility, snapshot, replay and multiplayer contracts, with
explicit progress compatibility and restart/removal behavior. Qualify the
particular mechanism before adding it; no universal enhancement/plugin framework
or alternate production renderer is required in advance. Libretro retains
frontend ownership of presentation, speed, shaders and persistence.

## Limits and change boundaries

Keep implementation choices local enough to change without rewriting the machine
or migrating unrelated user data. This does not mean unlimited resource use or
support for every future host. Distinguish the source and scope of each limit:

| Kind | Rule |
| --- | --- |
| Modeled hardware or external protocol | Derive widths, counts and behavior from the relevant contract. Guest controller ports and libretro ABI obligations are real constraints; do not turn them into unrelated host-device, worker or storage limits. |
| Protective bound or coordination invariant | Preserve bounded decoding, allocation, execution and work queues, and rules such as one Auto trial in flight. Change a bound only with evidence that safety, ownership and the intended behavior remain valid. |
| Host resource policy | Choose cache sizes, worker counts, trace budgets, buffering and optional-quality ranges from capabilities and measurements; identify an early conservative default as provisional until relevant evidence exists. Keep units, rationale and exhaustion behavior with the owning subsystem. An internal default may be a local constant; adjustment need not mean a user-facing setting or live resizing. |
| Persisted or externally consumed contract | Deliberately define representation, identity and compatibility when a format/API first gains a real consumer. Temporary capacities, backend list positions, dependency layouts and development-machine paths must not accidentally become its permanent limits. |

Use storage and indexing appropriate to the represented domain. Fixed arrays and
preallocated bounded buffers are valid when justified; an arbitrary host capacity
must not determine guest numeric widths or serialized collection/identifier ranges.
Preserve specified guest wrapping semantics. Check host size arithmetic and
narrowing conversions, and handle identity/generation exhaustion without aliasing
live resources or silently shortening work. Changing an ordinary host budget
should not require a guest-schema or ordinary-save migration.

Define what happens at capacity: optional compilation or cache work may be deferred
or safely evicted; required guest work must preserve state and ordering through
valid backpressure, a safe execution exit/fallback, or an explicit resource failure.
Do not silently drop required events, wrap live identifiers, grow without a bound,
or count incomplete execution/comparisons as success. Optional trace truncation
is visible and need not fail a case whose required work and comparisons completed.

Keep compiler/renderer/OS representations within their owning integration when
they cross canonical-state, durable-data or shared-domain boundaries. A dependency
replacement should not require changing unrelated frontends or ordinary save data.
Use concrete private APIs and meaningful narrow adapters; this is not a wrapper
for every dependency, a universal plugin ABI, a generic scheduler or a migration
framework. Keep content identity distinct from display names, installation paths
and platform storage locators, while respecting frontend-owned save conventions.

When snapshots, settings, replays, case/results or other data become persistent or
externally consumed, define the relevant format identity/version, field meaning,
and supported handling of missing, unknown and incompatible data. Use explicit
encodings and stable semantic identities rather than native object layout or
incidental enum order. The one exception is build-bound pre-release machine
snapshots (D31): they use the derived layout because a fingerprint refuses them
in every build with another one. A core change that gives a stored value another
meaning or valid range, or changes its Postcard encoding, has to
[raise the version in the snapshot's tag](DECISIONS.md#d31-delivery-boundaries),
because the layout fingerprint doesn't see it. [Rust's layout guarantees](https://doc.rust-lang.org/reference/type-layout.html)
and [Cargo's compatibility guidance](https://doc.rust-lang.org/cargo/reference/semver.html)
do not make an application's file or CLI contract automatic. Keep unpublished
internal APIs easy to refactor; qualify only compatibility that is actually promised.

Choose the change path by data purpose. Preserve cartridge/Controller Pak saves
and manual preferences through supported conversion/import or safe rejection
without overwriting the original. Versioned pre-release snapshots may be rejected
clearly when incompatible; perpetual pre-release compatibility is not required.
Disposable compiled caches and learned startup hints may be invalidated/rebuilt
without resetting saves or manual preferences. Failed decoding or conversion must
not partially replace active state or destroy recoverable data.

Honor external limits at the adapter boundary. The standard
[libretro serialization contract](https://docs.libretro.com/development/cores/developing-cores/#retro_serialize_size-retro_serialize-and-retro_unserialize)
does not allow the reported state size to increase between content load and unload.
Variable-size states require an explicitly selected negotiation supported by the
[pinned API and acknowledged by the frontend](https://github.com/libretro/libretro-common/blob/master/include/libretro.h);
implementing that extension is not required now. Honor the actual agreement without
freezing the core's Rust layout or imposing the same buffer representation on
standalone files. Review consequential choices through
the [existing tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs) and use
[focused capacity/format checks](TESTING.md#capacity-and-format-boundaries).

## Canonical state and guest time

Canonical state contains everything modeled that can affect a later guest observation: CPU registers/control/translation/cache state; RSP registers, vectors, accumulators and flags; physical/local memory; device registers; interrupt and transfer progress; RDP/TMEM/auxiliary state; VI/AI progression; cartridge/accessory state; and serializable guest events.

State can be explicitly owned inside a reused foreign component; its meaning must still be captured completely. Host pointers, compiled addresses, compiler IR, Vulkan handles and native thread stacks are not authoritative serialized state. A native service's explicit Rust state also needs the [ordinary continuation test](#native-specialization-and-services) before it can share this machine contract. Early state tests qualify only the implemented subset.

Define guest numeric widths, byte order, stable observation order, and the
serialized representation explicitly. Native Rust object layout, unordered
container iteration, and host-specific paths are not canonical serialization
contracts. Keep the implemented portable subset reproducible across eligible
execution environments.

Use exact integer/rational clock conversions and documented event ordering.
Distinguish an operation's request, resource access, visible effects, emulated
completion or interrupt, and host computation completion. Model guest timer
wrapping separately from host bookkeeping. Keep typed operation identities and
explicit, serializable progress for interruptible operations so continuation
preserves effects exactly once. Add timing detail when N64 evidence requires it.

Treat the current stall costs and batching rules as a modeled profile. Keep
retirement counts, elapsed guest ticks and observation deadlines explicit.
Optimized execution can commit a prefix that reaches the same observation
boundary or hand control back before a relevant access. If independent evidence
shows that a transfer, interrupt or first observer can interleave inside an
access or region, expose that unfinished work at the point of interleaving.
Keep calibrated timing and due-event order in the machine so the compiler,
renderer and host pacing can consume a refined model.

Host pacing may wait for results while guest order stays fixed. Host elapsed time, thermal pressure and GPU completion must not choose guest event order. VI fields and region behavior determine output progression; there is no universal fixed 60 Hz machine loop.

## Peripheral state and host boundaries

[D25](DECISIONS.md#d25-delivery-boundaries) applies the shared-machine contract
to [documented peripheral families](PERIPHERALS.md). Add concrete device state
at the bus that owns its guest behavior. Four independent controller ports
can each have a device, no device, or a pad with a separate accessory state.
Retain the distinction between console reset, PIF line reset, device
Reset/Info and changes in host attachment. A controller with an empty
accessory slot and an absent controller have different communication outcomes.
A host reconnect changes the input source. It changes guest presence only
when the selected emulated configuration calls for that transition.

SI owns the transfer of PIF RAM and its completion/interrupt. PIF parses and
executes prepared Joybus frames and publishes receive flags. The Rust model
can keep these closely coupled without conflating the guest boundaries. Joybus
devices own response bytes, device-specific reset and status transitions, CRC
behavior and media progress. A cartridge serial device on channel 4, a PI-mapped
cartridge board and a DD expansion have different attachment and address
contracts. Preserve request, guest access and completion/interrupt ordering
across interpreters and accelerated paths, including fast-path exits before
effects when required. Model progress at the evidenced guest boundary. Scope
precise wire timing, unsupported commands and open/no-response behavior to
the affected device and transaction.

Keep per-port identity, attached media identity and state, timing origins,
input samples and pending transfers in the canonical machine or its recorded
event stream as their observation boundary requires. A restore validates
device and media identity, schema and complete pending state before replacing
the session. Prefer concrete Rust device types and existing bus/session
interfaces. Add shared code when multiple observed device behaviors warrant
it. Host paths, USB handles, microphones, recognition engines, webcams,
printers and sockets are owned by the applicable adapter or frontend.

The adapter negotiates available host resources. The device model defines
the guest response to an absent resource or an observed event. Bind configurable input and insertion/removal events to a guest
observation point, and retain the consumed data or explicit outcome required
for deterministic continuation. Media mounted for write access have one
persistence owner, with validation, commit and recovery independent of
snapshots. Keep verified originals recoverable through invalid media,
interrupted conversion, write failure and adapter disconnection. Prefer
read-only source media and overlays for large writable or unfamiliar formats.

Separate virtual device effects from delivery to the host. Commit durable
writes, physical bus effects, print jobs, external exports and network sends
only for accepted execution. On restore or cancellation retire stale host work,
discard speculative output and reconcile reversible output such as rumble
to the committed port state. Historical replay suppresses external delivery.
Input captured from a live source can be recorded
for replay. A raw transaction that consumes hardware state or writes physical
media can be irreversible. Use an independently qualified virtual/recorded
path or restrict rewind, runahead, replay and rollback for that session.
Publish a clear reason in the host workflow when capabilities conflict.

## Modeled machine profiles

- [Unsupported guest operations](#unsupported-guest-operations)
- [M0 reference diagnostic](#m0-diagnostic-contract) and [M1 direct load](#m1-direct-load-diagnostic)
- Kernel CPU: [exceptions and COP0](#kernel-address-error-test-profile), [coprocessors and floating point](#coprocessor-execution), [TLB, caches and LL/SC](#translation-caches-and-reservations)
- Cartridge: [supplied bootstrap](#supplied-bootstrap-diagnostic-rom), [cold IPL3](#cartridge-ipl3-handoff), [direct test and bus](#direct-cartridge-execution-test), [RDRAM/RI](#rdram-and-ri), [RSP/SP](#rsp-and-sp), [CPU timing](#cartridge-cpu-timing), [SP DMA timing](#sp-dma-timing), [PI and saves](#pi-and-cartridge-saves), [MI and DPC](#mi-and-dpc), [snapshot](#direct-cartridge-snapshot)
- Cartridge I/O: [SI and Joybus](#cartridge-si-eeprom-and-controller-pak), [AI](#cartridge-audio-dma), [VI](#cartridge-video-interface), [host session](#cartridge-host-session)

### Unsupported guest operations

This index groups the three unsupported exits in [execution.rs](../crates/pinch64-core/src/execution.rs)
by decoder and failed condition. Offsets are hexadecimal bytes after mirror
decoding. Each row includes aliases and the instructions that use the same
bus operation (including COP1 transfers). **Unknown** means no reliable
answer for the stopped case in the linked sources. **Measured** refers to
the specific probe cited in the linked section. **Documented** describes
the hardware operation even when the profile lacks the state to perform it.
An exception delivered to guest code, a request to publish graphics,
a diagnostic capture error and a fallback to reference execution are
separate outcomes. [Boot](../crates/pinch64-core/src/boot.rs) selects
devices and initial state. Its unsupported exits in tests exercise these
same paths.

#### CPU instruction stops

See [reference.rs](../crates/pinch64-core/src/reference.rs) and the
[VR4300 instruction and exception sources](#kernel-address-error-test-profile)
(NEC U10504EJ7V0UM00, chapters 5, 6, 11 and 16).

| Instruction or condition | Console evidence and remaining limit |
| --- | --- |
| Signed DIV with conflicting divisor signs near either digit threshold | Measured alternating quotient patterns in [Thar0's data](https://github.com/Thar0/N64-IntegerMulDiv-Test/blob/ba98a31ff5491be866a94b69230589d235464b5e/README.md#L37-L63). Unknown endpoint rounding with incoming dividend bits. |
| BLTZAL, BLTZALL or BGEZALL using r31 as source, direct J/JAL crossing regions in a slot, another transfer needing a slot or ERET in a displaced slot | Unknown source/link order, target high bits or restart state. [Measured adjacent cases](#coprocessor-execution) include BGEZAL sampling the old r31 and two nested transfers. |
| Fixed fields of SPECIAL in the profiles without COP0, and unsupported fixed fields or selectors of COP0/1/2 moves, controls, branches, arithmetic or conversions | Unknown for encodings left undefined by NEC. Reserved selectors already delivering RI or a floating-point exception are excluded. See [coprocessor decoding](#coprocessor-execution). |
| FR clear, C.cond.D with odd fs or ft | Unknown. NEC leaves the pair undefined. The linked Nemu comparisons cover even pairs. |
| CU2 enabled, operations outside latch moves and the two recognized RI cases, including LWC2/LDC2/SWC2/SDC2 | Unknown bus and latch effects. [Measured unusable exceptions](#coprocessor-execution) only cover the disabled path for these transfers. |
| [COP0](../crates/pinch64-core/src/cop0.rs) doubleword moves of Index, PageMask, Config, WatchLo/Hi and DMTC0 Wired, rejected Status bits, MTC0 changing Config BE/EP or enabling a watch above 32 physical bits | Unknown doubleword results on narrow registers and rejected bit combinations. Documented configuration and address comparisons require bus modes or watch bits outside the model (NEC ch. 6). |
| [TLB](#translation-caches-and-reservations) TLBR before installation, TLBWR with Random above 31, TLBP with competing matches or noncontiguous mask, translation matching a noncontiguous mask, narrow ERL low segment with nonzero upper bits | Unknown reset contents, entry choice, probe result or translation. A normal multiple-match translation takes the separate shutdown path. |
| CACHE outside 00/01/04/05/08/09/0d/10/11/14/15/18/19, uncached aliases outside the [specified index and KSEG1 cases](#translation-caches-and-reservations), I Fill/Hit Write Back under Repeat, dirty replacement or Create Dirty Exclusive without suitable backing | NEC ch. 11 documents line movement for ordinary cacheable memory. Unknown for other selectors, uncached targets or conflicting bus modes. Exact checks backing before modifying the line. Fast has its own [cache model](#fast-engine). |

#### Address and device stops

The [memory map](https://n64brew.dev/wiki/Memory_map?oldid=5763)
documents the device windows. Unknown responses include every remaining
hole, absent device, unhandled mirror and rejected access width after
the handlers below, including DPS. No general open-bus value follows
from a register being reserved or write-only.

| Access | Console evidence and remaining limit |
| --- | --- |
| Fetch outside backed instruction lines or readable uncached RAM, SP memory and ROM, including busy PI ROM fetch | Busy PI fetch admission and retry are unmodeled. Data-only replies elsewhere do not establish a fetch result. See [cartridge bus](#direct-cartridge-execution-test). |
| Cached data miss without a readable line, dirty eviction without a writable line, cached chip-register store, LL/LLD/SC/SCD or reverse-endian transfer outside eligible RAM | [Documented](#translation-caches-and-reservations) RAM fills, writebacks, reservation and lane selection. Unknown device side effects, atomicity and line data elsewhere. |
| LD/SD, LDL/LDR/SDL/SDR and partial transfers beyond the [supported RAM and device lanes](#direct-cartridge-execution-test), including a second word outside RAM | Unknown beat selection or reply. Word and narrow accesses can reach different devices. A word result alone cannot supply the other lanes. |
| [MI](#mi-and-dpc) MODE EBUS commands, Upper on uncovered RAM or chip loads, Upper with Repeat merge stores, Repeat on instruction transfers, unanswered misses, unsupported register or row spans and unbacked second words | Documented EBUS accesses the ninth bits. Their transfer rules are missing. Measured inconsistent Repeat fills and unknown consumption or lane routing outside the linked probes. |
| [RDRAM](#rdram-and-ri) inactive bus, broadcast reads, Row accesses beyond the directed word, directed Delay writes, invalid broadcast setup or delay, unwritten register stores, current programming outside chip routing | Documented chip selection and reset protocol. Unknown row contents, analog calibration or response outside that protocol. The linear profile stops beyond installed RAM. |
| RI MODE reset after Delay, 14 read/write, 18 read, 1c read/write | [Documented](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302) reset, error flags and bank state. Device reset timing, all error sources and open rows are missing. Unknown latency control at 14. The source labels burst-size effects speculation. |
| [SP](#rsp-and-sp) PC write while running, BIST, programming DMA addresses or lengths with a full queue, conflicting DMA and DPC access | Unknown running redirect, test result, third request or arbitration. Measured two-entry operation does not establish overflow behavior. |
| [DPC](#mi-and-dpc) CURRENT/STATUS with uncertain fetch position, writes to CURRENT or counters except CPU CLOCK, stalled or ambiguous START/END, decreasing END below accepted bounds, conflicting STATUS pairs, changing held XBUS or flushing pending work | Unknown fetch-ahead, discard and read-only write effects. Applies also to RSP COP0. See [write_with_window](../crates/pinch64-core/src/dp.rs). |
| DPC submission or thaw with unavailable command data, unresolved overlap, unrepresentable service time or intake, TMEM, command and sync queues, or memory effects without a renderer | Documented command fetch, drawing, texture loads and sync interrupts. Missing backing, renderer or scheduling capacity prevents preserving those effects. |
| [VI](#cartridge-video-interface) 38/3c or unsupported non-word transfers | Unknown unused offsets and lane behavior. |
| [AI](#cartridge-audio-dma) 18/1c, LEN outside RAM including carry, LEN/DACRATE/BITRATE underclocking a buffer, unsupported phase changes | Documented DMA and serial clocks. Unknown invalid-span samples, unused registers, underclocked output and paused or empty-entry phase. |
| [PI](#pi-and-cartridge-saves) 3c, writes to 34/38, busy CART_ADDR and length reads or DRAM_ADDR outside ROM upload, refused PIO and DMA | Unknown transient readback and arbitration. [PI DMA](../crates/pinch64-core/src/pi.rs) rejects odd save or outbound lengths, outbound non-save DRAM misalignment to eight bytes, RAM outside a linear layout, unselected RAM on an inactive chip bus or at the end of the 24-bit address, rejected page or device spans and unserved directions. Documented DMA does not establish bytes beyond the selected device. |
| ROM, SRAM, IS-Viewer and disk accesses outside [board-specific operations](#direct-cartridge-execution-test), including DMA contention, viewer DMA and boundary crossings | Unknown board response or bus ownership. Only explicitly decoded empty regions use PI open bus. |
| [Flash](../crates/pinch64-core/src/flash.rs) outside array, page, ID or status bounds, stores outside the command port, page and status modes and [ignored array or ID words](#pi-and-cartridge-saves), commands outside 3c/4b/78/a5/b4/d2/e1/f0 or refused erase/program | Unknown model-dependent command and busy behavior. See [save protocols](#pi-and-cartridge-saves). |
| [SummerCart64](../crates/pinch64-core/src/sc64.rs) store across 64 KiB, inaccessible buffer, AUX, rejected command or argument, writable ROM and readback of guest-written SDRAM | Documented writable storage requires retaining and routing board data. Unknown replies outside the [implemented board protocol](#direct-cartridge-execution-test). |
| [SI](#cartridge-si-eeprom-and-controller-pak) reads except 00/18, writes except 00/04/10/18, wrong PIF target, misaligned or unbacked frame, refused overlaps | Documented 64-byte transfer and measured busy/error paths. Unknown other strobes, data and ordering. |
| [Direct PIF](#direct-pif-ram-access) unwritten words from 24 onward, pending DMA conflicts, unsupported control bits or CIC challenge, incomplete configuration, malformed or unsupported [Joybus frames](#pif-layout-and-command-execution) | Documented serial processing. Unknown unwritten bytes, packet overlap, wrap, missing command or unsupported device replies. Includes rejected peripheral command, address, length and check bytes (EEPROM, RTC block 3, Pak and [voice](#voice-recognition-unit)). |

#### RSP and diagnostic profiles

| Access or instruction | Console evidence and remaining limit |
| --- | --- |
| [RSP step](../crates/pinch64-core/src/rsp.rs) in SSTEP with REGIMM or conditional branch, MFC0 SP at ffc, or MFC0/MTC0 DPC | [Documented](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376#SP_STATUS) wrong branch path possible. Unknown wrapped readback or DPC effect. |
| RSP jump or branch in a slot, unsupported scalar opcode/function or fixed field, REGIMM except 0/1/16/17, malformed COP0 or COP2 move, COP0 outside c0–15, vector transfers with subtype above 11 | Unknown pipeline and data effects. [Measured legal operations](#rsp-and-sp) do not define these words. All 64 vector compute functions have dispatch entries. SP/DPC refusals above also stop the issuing move, including DPC moves without an attached port. |
| [M0](#m0-diagnostic-contract) and [M1](#m1-direct-load-diagnostic) outside direct mapping, RAM bounds or the diagnostic decoder, including nested slots, link aliases and operations requiring absent COP0, coprocessors, trap delivery, HI/LO, merge, atomic or cache state | Documented ordinary VR4300 execution or exception delivery (NEC ch. 6 and 16). Reduced profiles lack those facilities. The kernel test and bootstrap likewise stop where no backing device exists. Unknown malformed encodings as above. |
| [M1](../crates/pinch64-core/src/m1.rs) outside exact VI/AI/SI word offsets, VI reads 0c/14/20/2c, writes 0c/10 or non-profile burst/sync/leap values, AI BITRATE other than 15, disabled/busy nonempty LEN or active control/rate changes, SI outside its single port-1 frame or sequence | Documented programmable video timing and interrupt, audio FIFO and serial devices in the cartridge sections above. The fixed NTSC fixture, single audio buffer and scripted poll deliberately omit them. Unknown invalid DMA and packet cases remain stopped in both profiles. |

### M0 diagnostic contract

`pinch64-core` owns the PC, 32 64-bit GPRs, physical RAM bytes, retirement
position, and any pending branch delay slot. The direct-test reset uses the
specified entry PC and zeroed GPRs and RAM. The 16 KiB low physical RAM window
covers the initial case. It leaves the N64 memory map and future RAM
configuration open. Virtual addresses use 64 bits. The subset translates
sign-extended KSEG1 addresses to 32-bit physical addresses, then independently
checks their range in the implemented RAM window. The host range conversion uses
checked indexing and size arithmetic. Word inspection reads aligned big-endian
bytes. An unavailable range or unaligned observation returns `None`.

M0 guest time counts retired instructions from reset. The count orders covered
boundaries and gives diagnostics a progress coordinate. Cycle timing and COP0
`Count` are outside this model. A caller may measure host elapsed time alongside
the progress coordinate. The instruction budget and host measurements live
outside the canonical machine. Counter exhaustion prevents another retirement.

At a boundary, a due caller-scheduled event yields control first, then a
requested next PC can stop execution, then an exhausted budget stops additional
work. An event return leaves the next instruction and pending delay slot intact.
The caller services that event before resuming. A branch preserves both the
branch PC and the post-delay-slot PC until the slot retires, including the
fall-through resume PC for a branch outside the taken path. CPU observation
copies explicit fields and RAM observations read bytes without bus effects or
guest progression.

Before leaving an instruction boundary, a backend must materialize GPRs, the
next PC, retirement position, RAM effects, and pending branch state for the work
that retired. An address-error exit reports the access and faulting virtual
address before delivery, with the faulting PC and pending branch state intact.
The M0 and M1 diagnostics stop at that exit. An unmapped address or unsupported instruction exits before
that instruction has effects. Unavailable optimized coverage or a rejected
assumption preserves the same boundary so the reference backend can continue
where supported. The M0 code defines the exit contract for these future backends. The snapshot
harness retains the CPU fields and full RAM window as an in-memory value for
this core build.

The optional diagnostic fingerprint is SHA-256 of this byte sequence, in order:

1. The literal ASCII `pinch64/m0-state/v1` and one zero byte.
2. Next virtual PC and retirement position, as two big-endian `u64`s.
3. GPRs r0–r31 in index order, as big-endian `u64`s.
4. A byte `0` if no delay slot is pending. Otherwise byte `1`, then the branch
   PC and post-slot resume PC as big-endian `u64`s.
5. Exactly `0x4000` RAM bytes, in ascending physical address order from zero.

Callers compare explicit required observations. The fingerprint aids divergence
checks and uses its own encoding tag. Snapshot restoration uses the in-memory
value. A trace, execution budget, external input record, and host timing stay
with the caller. Apply a recorded test byte at its retirement boundary in the
original order at that time. The applied byte becomes part of canonical RAM.

### Kernel address-error test profile

The kernel direct-test loader enables a scoped COP0 and uses 32-bit kernel
addressing, big-endian memory, BEV and ERL clear, and uncached KSEG0
(Config.K0 = 2). KSEG0 and KSEG1 both translate to the same physical RAM
window. Guest code at physical `0x180` is the general exception handler
at `0xFFFFFFFF80000180`. This preparation supplies test RAM directly.

An alignment exception updates BadVAddr and ExcCode, clears Cause.CE
as in the pinned address-error cases, and stops before retiring or
committing the faulting instruction. Entry sets EXL and consumes any pending
delay slot. EPC records the branch PC when BD is set. A nested entry preserves
EPC and BD. `AddressErrorDelivered` returns at the vector before handler
fetch, at the faulting instruction's retirement position. A new run can
execute the handler. Returning at delivery also bounds a run when the
first handler instruction faults again without advancing guest time. The handler can read
BadVAddr, Count, Compare, Status, Cause and EPC via MFC0, write Count,
Compare, Cause and EPC via MTC0, and return via ERET. Cause writes update
IP0 and IP1 while preserving the remaining Cause fields.

WatchLo enables read and write matches independently and selects a physical
eight-byte block. WatchHi retains its low four bits for readback. Enabling
a match requires WatchHi to be zero because the VR4300 physical address
ends at bit 31. Data address and TLB faults take priority. With EXL clear,
a match precedes data cache, RAM, and device effects, leaves BadVAddr alone, and delivers
Cause code 23 to the active general exception vector. EPC and BD follow
the normal exception rules. Instruction fetch and CACHE do not match.
The COP0 register and exception state are already part of snapshots.
NEC U10504EJ7V0UM00 §§6.3.8, 6.4.3 and 6.4.17 define these fields and
effects. The comparator at the pinned ares revision exposes the fields
but does not check CPU memory accesses for Watch. With EXL set, a matching
access takes effect and its Watch is postponed. Cause gains no pending bit.
The first postponed match is part of COP0 state. It is taken before the
first instruction that issues with EXL clear, ahead of an interrupt that is
eligible there and of that instruction's fetch faults. It stays pending if
WatchLo is disarmed. The RDP draw window refuses to open, step or project an
idle loop while one is pending. Batches also stay off as a precaution,
although no batch can clear EXL or match a watch. Accu64 ID 9 measures the
MTC0 Status path on the console. Delivery at an ERET target, the choice of
the first match and the priorities follow NEC §6.4.17 or are inferred.

DMFC0 zero-extends the 32-bit Status and Cause values. MFC0 sign-extends
them. Both write widths accept the same implemented fields and ignore
the upper source word and Status bit 19. Status.CH, CE and DE retain
software values. CH has no hardware update in the reference. The parity
compatibility bits do not drive CPU behavior. Status.CU3 retains its
software value, and COP3 still raises RI with either setting. Status.TS
is read-only. Cause writes can set or clear
only IP0 and IP1. They preserve the pending timer and RCP levels and the
saved exception fields. These wide transfers follow the [pinned VR4300
Status probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs)
and [ares COP0 comparator](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-scc.cpp).
The NEC manual leaves doubleword transfers on 32-bit registers undefined.

PRId reads `0x00000B22` in the VR4300 reference profile. The published
VR4300 probes also identify revision `0x00000B10` on some units. PErr
retains its low eight diagnostic bits and does not drive parity
exceptions. CacheErr reads zero. Both transfer widths use the same
fields, and stores to PRId and CacheErr retire without changing them.
See NEC §§5.4.5 and 6.3.10–11, the
[pinned register probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs),
and [ares COP0 register access](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-scc.cpp).

COP0 register numbers 7, 21–25 and 31 read the same last-write latch.
MFC0 sign-extends its low word and DMFC0 reads the full value. Each
accepted MTC0 or DMTC0 captures the source before register masking.
BadVAddr is read-only, and writes also drive the latch. Reads and other
instructions leave it alone. The direct profiles initialize it to zero.
The pinned VR4300 probes above establish shared readback and full-source
MTC0 capture on unused registers. The pinned ares comparator applies
full-source capture to both transfer widths across COP0 destinations.

With 32-bit addressing, an address with bit 31 set whose upper half fails
to sign-extend it raises AdEL or AdES before translation or bus access.
With bit 31 clear, [any upper half reaches the TLB](#narrow-addresses). Address
errors update Context and XContext with the failed address's page
fields and preserve the configured PTE bases, including on nested
entry. These effects follow the [pinned VR4300 probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/address_error_exception/mod.rs)
and are corroborated by [ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/memory.cpp).

NEC §6.4.7 leaves the Context and EntryHi VPN fields undefined. Pinch64
records the fault address's region and VPN2 in EntryHi and preserves ASID
for every address error, including a failed 32-bit sign-extension check.
Narrow user addresses [record their low word](#narrow-addresses) instead.
TLB faults update EntryHi in both modes as specified. The
[pinned VR4300 64-bit load probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb64/exceptions.rs)
checks the tag with ASID zero.

With [32-bit addressing](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/jr_sc_ip2.c#L301-L322),
[Accu64 JSI1](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/docs/qualification/cpu.md#L1591-L1608)
faults on SC at `0420a0e2` in a JR delay slot. In both EXL states
the [handler's MFC0](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/jr_sc_ip2_program.S#L125-L136)
reads `0420a09c` after a [seed of `0051e09c`](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/jr_sc_ip2.c#L154-L172).
An existing EXL preserves the earlier EPC and BD while the tag changes.
Using the full tag across fetch, load and store errors is an inference
from the two probes and [shared capture in ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/memory.cpp#L208-L236).
The user-mode probes [below](#narrow-addresses) measure the tag after a
misaligned address and after a failed sign-extension check. Changing the
tag after a failed check in 32-bit kernel or supervisor mode is an
inference from them, as are its upper bits after any address error there.

ErrorEPC initially reads zero in the direct profiles. MTC0 and DMTC0
write the full register. MFC0 sign-extends its low word and DMFC0 reads
all 64 bits. While software sets Status.ERL, the low 2 GiB address range
bypasses the TLB and uses uncached physical addressing. KSEG0 and KSEG1
keep their normal mappings. ERET with ERL set redirects to ErrorEPC
and clears only ERL. Otherwise it redirects to EPC and clears EXL.
Both paths clear LLBit and execute no delay slot. Reset, NMI and cache
error entry are separate from software writes of ERL. See NEC VR4300
U10504EJ7V0UM00 §5.2.4, §6.3.12, the ERET instruction description, and
[pinned Nemu ErrorEPC readback](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs).

ADD, ADDI, SUB, DADD, DADDI and DSUB detect signed overflow at their
respective word or doubleword widths. Overflow returns
`ArithmeticOverflowDelivered` at the same general vector, with Cause.Ov
and unchanged destination register, BadVAddr, and retirement position.
An overflow in a delay slot records the branch PC and BD. Nested entry
preserves EPC and BD under EXL. ADDU, ADDIU, SUBU, DADDU, DADDIU and DSUBU
wrap at their instruction width. In COP0-enabled profiles the word
forms use the sources' low words even when the upper bits differ from
their sign extension. The result is sign-extended from bit 31. The
pinned VR4300 probes establish the noncanonical operand results. Pinned
ares checks overflow at the low-word sign bit for ADD, ADDI and SUB.
The portable diagnostic retains its original operand guard for ADDU
and ADDIU. See NEC VR4300 U10504EJ7V0UM00 §6.4.15 and the individual
instruction definitions.
[Pinned VR4300 probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/nemu_port.rs) ·
[Pinned ares arithmetic](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp)

SLTI and SLTIU sign-extend the 16-bit immediate before comparing the full
GPR, using signed and unsigned ordering respectively. XORI zero-extends
its immediate and preserves the source's upper 48 bits. See NEC VR4300
U10504EJ7V0UM00 pp. 506–507 and 543.

In COP0-enabled profiles, SRA shifts the full 64-bit operand before
truncating and sign-extending the 32-bit result. SRL shifts the low word
logically and sign-extends the result. The pinned VR4300 probes measure
these immediate cases with non-sign-extended inputs. The pinned ares
comparator applies the same operand rules to SRAV and SRLV, using the
low five count bits. The portable direct-test profiles retain their
existing sign-extended operand guard for these right shifts.
[Pinned VR4300 cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/shifts.rs#L59-L129) ·
[Pinned ares shift operations](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L860-L874)

DIVU divides the low unsigned word of each source and sign-extends the
32-bit quotient and remainder into LO and HI. NEC U10504EJ7V0UM00 p. 418
defines the operand and result widths. A zero low-word divisor produces
an all-ones LO and a sign-extended dividend in HI, including when the
divisor's upper word is nonzero. The pinned VR4300 probes measure division
by zero, and pinned ares corroborates the case where only the low word
of the divisor is zero.
[Pinned VR4300 division cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/div.rs#L143-L179) ·
[Pinned ares division](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L304-L326)

Signed DIV takes the signed low word of RS (NEC U10504EJ7V0UM00 p. 416).
If RT bits 31 and 63 agree, use the **entire signed RT**, including for
the zero test. The [earlier 35-bit description](https://n64brew.dev/wiki/VR4300?oldid=5486#Sign_extension_bugs)
differs from [Thar0's later hardware comparator](https://github.com/Thar0/N64-IntegerMulDiv-Test/blob/ba98a31ff5491be866a94b69230589d235464b5e/src/test_main.c#L63-L79)
and the [recorded results](https://github.com/Thar0/N64-CPU-Tests/blob/fca9f40600f3bad680235b55d5a6ada486094418/div_data.bin).

When those bits differ, [measured quotients](https://github.com/Thar0/N64-IntegerMulDiv-Test/blob/ba98a31ff5491be866a94b69230589d235464b5e/README.md#L37-L63)
often alternate bits in magnitude. Some digits repeat. The following
behavioral rule is inferred from the recording. It makes no claim about
the physical divider circuit.

* Let `U = 2^64`, `D = abs(signed64(RT))` and `m = U - D`. This takes
  the divisor magnitude using bit 31 as the sign. Start the quotient
  magnitude with a leading zero.
* For each remaining bit from 30 down to 0, let `v` be the prefix so far
  and `b` its last bit. The odd multiplier `2v + 1` tests the midpoint
  between the two possible extensions. Reduce
  `(-1)^b (2v + 1) m` modulo `16U`. Repeat `b` in the interval
  `[13U, 13U + D)`. Otherwise append the opposite bit.
* The recording cannot resolve the effect of incoming dividend bits at
  either endpoint. At bit `i`, if the distance to either endpoint is at
  most `abs(signed32(RS)) >> i`, stop as unsupported before retirement,
  HI/LO writes or divide waits. This covers either direction of a shift
  by the dividend prefix.
* Negate the magnitude when the operands' **word** signs differ.
  The low word of `RS - RT × LO` supplies HI. Sign-extend both words.

SYSCALL, BREAK and taken integer conditional traps deliver Cause.Sys,
Cause.Bp or Cause.Tr through the same general vector in reference execution
and integer IR. False trap
conditions retire normally, including comparisons that use a
sign-extended immediate in an unsigned comparison. The instruction's
software code remains part of the guest instruction word. The delivered
exit preserves the precise EPC, BD and EXL behavior above. See NEC
VR4300 U10504EJ7V0UM00 §6.4.10–11 and §6.4.14.

Reserved primary, SPECIAL, REGIMM and COP0 selectors in the COP0-enabled
profiles deliver Cause.RI at the general vector. The exit includes the
attempted word and preserves the existing EPC, BD and EXL behavior.
Ordinary RI, syscall, breakpoint, trap and overflow entries clear
Cause.CE. The [pinned CPU exception cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/mod.rs),
[trap probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/traps/mod.rs#L181)
and [overflow probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/overflow_exception/mod.rs)
observe CE=0 after an earlier COP2 unusable exception set CE=2.
NEC's §6.4.13 reserves a SPECIAL instruction by its sub-opcode (bits 5:0)
alone, so a nonzero fixed field raises no RI. The same profiles run such a
word as the one with the field clear, while the load interlock still compares
the encoded rs and rt. That is inferred: the manual prints these fields as zero, the
[pinned ares interpreter](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter.cpp#L95-L160)
ignores them, and no console result is known. A fan-made game runs a DSRLV
with its shift field set.
In COP0's CO space, function 0x10 (obsolete RFE) delivers RI. The other
unallocated CO functions retire without changing the TLB. CO operands
in bits 24:6 are ignored. Covered TLB commands still enforce their
existing validation. See NEC U10504EJ7V0UM00 §6.4.13 and the
[pinned nemu64-test decode probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/reserved.rs).
Valid uncovered operations still return an unsupported exit.

#### Coprocessor execution

The recognized word CFC0 and CTC0 encodings and four standard BC0
selectors retire sequentially when COP0 is usable. CFC0 preserves its
destination, CTC0 does not drive the COP0 write latch, and BC0 installs no
delay slot. The pinned Nemu cases distinguish recognition from RI. The
pinned ares decoder supplies the no-effect behavior for operands and branch
flow. The NEC generic branch descriptions give normal coprocessor branch
semantics. Its generic control-transfer descriptions exclude COP0. See the
[pinned Nemu selector cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/reserved.rs#L283)
and [pinned ares decoder](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter.cpp).

With Status.CU2 clear, the COP2 primary opcode and its load and store
opcodes deliver Cause.CpU with CE=2 before checking a data address.
With CU2 set, MFC2, CFC2 and DMFC2 read the same CPU latch regardless of
register number. MFC2 and CFC2 sign-extend its low word and DMFC2 reads all
64 bits. MTC2, CTC2 and DMTC2 replace all 64 bits. Reference and integer IR
share the live width checks and latch effects. The pinned VR4300 tests
exercise control move usability. Control move values follow pinned ares.
The DCFC2 and DCTC2 encodings deliver RI with CE=2. Other enabled COP2 operations
remain unsupported, including the uncertain memory transfers. See
NEC U10504EJ7V0UM00 §6.4.12, [pinned nemu64-test COP2 probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop_unusable/mod.rs)
and [ares COP2 decoding](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-cop2.cpp).

MTC0 Status accepts CU1 and FR in the kernel and cartridge test profiles.
With CU1 enabled, MFC1 sign-extends a raw word and MTC1 replaces only that
word. DMFC1 and DMTC1 transfer the complete 64 bits. With FR set, each
name selects its own 64-bit register and word transfers use its low half.
With FR clear, a doubleword transfer selects the even member of a pair.
Word transfers select its low half for an even name and high half for an
odd name. Changing FR changes the view of the same bits. The profile
initializes raw FPR storage to zero.

MOV.S and MOV.D copy the full raw register and preserve FCSR. The
source reads its even alias with FR clear, while the destination names
its own raw register in either mode. This includes retaining the high
word on MOV.S and preserving exact NaN and subnormal payloads. See the
[pinned COP1 mode cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/full_vs_half_mode.rs)
for the hardware behavior where the manual leaves odd FR-clear operands
undefined. BC1F and BC1T read the FCSR condition bit and execute the delay
slot. BC1FL and BC1TL annul the slot if their condition is false. They
use the same signed displacement and pending-slot state as integer
branches. See the NEC VR4300 BC1F/BC1T and likely instruction definitions.

COP1 opcode dispatch with CU1 clear delivers Cause.CpU and CE=1 through
the general vector. It follows the existing bounded EPC, BD and EXL
contract and leaves the operands and retirement coordinate unchanged.
The handler can enable CU1 and retry with ERET. Further COP1
operations and pipeline timing remain uncovered. See NEC VR4300 U10504EJ7V0UM00 §6.4.12 and §7.2.2 and
the [pinned COP1 register cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/full_vs_half_mode.rs).

CFC1 reads FCR0 as `0x0a00` and CTC1 to it has no effect. CFC1 and CTC1
access FCSR at control register 31. CTC1 retains only `0x0183ffff`.
It commits FCSR before delivering FPE when a Cause bit has its
corresponding Enable set or when unimplemented cause E is set.
FPE enters the general vector before retirement, using the usual EPC,
BD and EXL rules. The handler can read and clear FCSR.
Reserved control registers remain outside the enabled COP1 profile.

FPE normally clears Cause.CE, including after an earlier COP2 fault.
The [CTC1 cycle probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs#L277-L428)
instead observe CE=1 before MFC1 and CE=2 before MFC2 with CU2 enabled.
On cartridge, a faulting CTC1 outside a delay slot inspects the next
resident cached kernel instruction for those moves. It does not issue
the move, fetch a missing line or deliver a second exception. Applying
the observation to other register operands is an inference. Cold or
uncached successors, other opcodes, disabled COP2, delay slots and direct
diagnostics retain CE=0. Pipeline timing remains unqualified.
See NEC §6.4.16, §7.2.3–4 and the
[pinned FCSR control cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

The [pinned register dependency probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L11360-L12592)
execute S and D SQRT, ABS, NEG, MOV, CVT.W, CVT.L and conversions between S
and D with a nonzero `ft`. Only `fs` supplies operand data. Keep nonzero
`ft` outside the supported profile for explicit rounding operations,
fixed-point sources and same-precision conversion encodings.

Reserved COP1 selectors, BC1 selectors above three, and undefined
function codes in S, D, W and L formats deliver Unimplemented Operation
through FPE with CU1 set. FCSR.Cause becomes E and the floating-point
operands, condition and sticky flags remain intact. With CU1 clear the
existing unusable exception takes precedence. See NEC §8.2.7 and the
[pinned reserved COP1 cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/reserved.rs#L320-L418).

LWC1, LDC1, SWC1 and SDC1 move raw bits through the same aligned
big-endian access paths as integer word and doubleword operations.
They use the transfer register view above, including low/high word
selection and even-pair doubleword aliasing with FR clear. CU1 is
checked before alignment, translation or bus access. A faulting load
preserves the FPR. Store faults preserve memory. Doubleword transfers
cover canonical RAM and use the same bounds as LD/SD. See the NEC
VR4300 memory instruction definitions and the
[pinned half-mode memory cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/full_vs_half_mode.rs).

The sixteen C.cond predicates for binary32 and binary64 set FCSR.C using
less, equal or unordered according to the predicate bits. Both signs of
zero compare equal. Infinities and subnormals follow numeric ordering.
For NaNs, the VR4300 raises Invalid if the predicate signals or a NaN
has its leading fraction bit set. Otherwise it tests the unordered bit
without a new cause. A masked Invalid sets the sticky flag. An enabled
Invalid delivers FPE with C and the sticky flags preserved. Each compare
replaces the prior Cause field.

With FR clear a single compare uses the even alias for fs and the named
raw register for ft. Double compares cover even operand names. Odd
double operands stop before effects in this mode because the NEC
manual leaves those encodings undefined. See the
[pinned VR4300 compare cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/compares.rs)
and the [single FR-clear cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/full_vs_half_mode.rs).
Compare uses bit ordering and updates the existing FCSR. Host floating
rounding and flush settings do not affect it.

ABS.S/ABS.D clear the sign bit, and NEG.S/NEG.D toggle it, for
normal values, zeros and infinities. A single result clears the raw
destination's high word. With FR clear the source uses the even alias
and the destination names its own raw register. A subnormal input or a
NaN with a clear leading fraction bit delivers unimplemented-operation
FPE. A NaN with that bit set raises Invalid. When masked, Invalid
produces the positive default NaN (`7fbfffff` or
`7ff7ffffffffffff`). An exception preserves the destination. These
instructions replace Cause and retain FCSR.C. See NEC ABS.fmt/NEG.fmt
and the [pinned sign-operation cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

CVT.S.W/L and CVT.D.W/L convert signed word or long operands with
FCSR.RM. A long source is a sign-extended 56-bit integer in the interval
[−2^55, +2^55). Outside that interval the operation takes E. An in-range
result can round to +2^55. An inexact conversion raises Inexact, and an
enabled exception preserves the full destination. Word inputs use only
the low 32 bits and single outputs clear the high word. In FR-clear mode
the source uses its even alias and the destination uses its exact raw
register. See NEC CVT.S.fmt/CVT.D.fmt and the
[pinned CvtS/CvtD vectors](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

SQRT.S and SQRT.D preserve signed zero and positive infinity. A
negative radicand other than negative zero or a guest signaling NaN
raises Invalid and uses the guest default NaN when masked. Subnormal
inputs and guest quiet NaNs raise E. Positive normal inputs produce
normal results. SQRT rounds according to FCSR.RM and reports Inexact
from the exact integer remainder. An enabled exception preserves the
full destination. With FR clear the source uses the even alias and the
destination uses its own raw register. Single results clear the high word.
See NEC SQRT.fmt and the
[pinned SqrtS/SqrtD cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

ADD, SUB, MUL and DIV in both precisions use the guest rounding bits
and the same FPR operand classification, FCSR causes and precise FPE
path as the other computations. For FR clear, fs uses its even alias and ft and fd
name their exact raw registers. Single results clear the high word.
Either unimplemented operand takes E before a masked or enabled
Invalid is evaluated. An Invalid result uses the guest default NaN
when the exception is masked. Any enabled cause prevents the result
write. Each masked cause adds its sticky flag, including when another
cause delivers FPE. The condition bit is preserved.

A tiny result with FS clear or Underflow or Inexact enabled takes E.
Tininess is measured after rounding at the operation's precision with
an unbounded exponent. That covers results packed to zero or minimum
normal. With FS set and both enables clear, the reference flushes the
result to signed zero or the smallest normal of that sign, according
to the rounding direction, and records Underflow and Inexact. Finite
nonzero division by zero records Division by Zero. Its masked default
is signed infinity. The numerical helper owns no guest state. See the
NEC VR4300 instruction definitions and §7.2.4, §8.2.4–6, and the
[pinned arithmetic cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

CVT, ROUND, TRUNC, CEIL and FLOOR convert S/D operands to signed W/L.
CVT obeys FCSR.RM. The four explicit rounding opcodes use nearest-even,
toward zero, toward positive and toward negative, respectively. The
word source range includes −2^31 and excludes +2^31. Rounding must
also fit the signed word result. Long conversion requires a source
strictly between −2^53 and +2^53. A subnormal, infinity, NaN or
out-of-range conversion takes E. Fractional conversions in range
record Inexact. An enabled exception preserves the full destination.
A word result clears its high word. With FR clear, the source uses the
even alias and the destination uses its exact raw register.
See NEC Table 8-2, the conversion instruction restrictions and the
[pinned Nemu conversion cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).
The standard encodings of these five operations with either W or L
source format take E before changing an operand. E replaces the FCSR
Cause bits and preserves the other fields. Normal COP1 usability takes
precedence. See NEC §8.2.7 and the pinned CvtW/CvtL cases above.
The source range check also follows the
[pinned ares cross-check](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-fpu.cpp#L369-L411).
The fractional boundary just below −2^31 has no discriminating
hardware fixture in those Nemu cases.

CVT.D.S widens normal binary32 inputs exactly. CVT.S.D narrows using
FCSR.RM, with the same after-rounding range, FS, cause and exception
handling as arithmetic. Signed zero and infinity retain their signs.
Guest signaling NaN raises Invalid and uses the destination format's
default NaN when masked. Guest quiet NaN, subnormal inputs and the
same-format encodings CVT.S.S and CVT.D.D take E. A single result
clears its high word. With FR clear, the conversion reads the even
source alias and writes the exact raw destination. See NEC CVT.S.fmt
and CVT.D.fmt, and the
[pinned CvtS/CvtD cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop1/mod.rs).

Big-endian LWL/LWR, LDL/LDR, SWL/SWR and SDL/SDR merge the selected byte
lanes of canonical RAM and the register. LWL and complete LWR sign-extend
the new word. Partial LWR preserves the upper 32 register bits, consistent
with the 32-bit addressing entries in the NEC VR4300 tables and the
[ares interpreter](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp).
These operations translate the original unaligned byte address. Uncached
LWL, LWR, SWL and SWR also reach the targets that uncached byte and
halfword accesses reach, with the same bus addresses and SysAD lanes. A
store drives the low word of the shifted 64-bit register, and those targets
take the whole word. LWL starts at its own address, so from the cartridge
at word offset 2 it takes bytes 4 and 5. LWR, SWR and complete merges start
at the aligned word. nemu64-test notes that a console's LWL from the
cartridge is
[like LH and LB](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/cart_memory/mod.rs)
and measures SWL and SWR as
[one word on the bus](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/mi/repeat.rs).
[Accu64 PRL1](https://github.com/rcombs/Accu64/blob/6de3fc7511084fd127b86cdab82bec756b157ea3/docs/qualification/memory-map.md#pi-cpu-rom-read-starting-halfword)
confirms both load starts through console data and the drained PI cursor.
Partial stores to these targets remain inferred. Pinned ares reads the aligned word for LWL, so it
differs at offsets 2 and 3. With MI Repeat armed, uncached SWL and SWR
outside RDRAM still stop. Uncached SDL and SDR also reach SP local memory
with ordinary MI settings. [Accu64 SLL1](https://github.com/rcombs/Accu64/blob/6de3fc7511084fd127b86cdab82bec756b157ea3/docs/qualification/memory-map.md#sll1-cpu-store-lanes-in-halted-sp-memory)
observed both banks through direct and uncached TLB aliases on a halted SP.
A full mask behaves like SD and preserves the second word. A partial mask
writes the whole shifted word at each selected address, including both
words for SDL offsets 1–3 and SDR offsets 4–6. The model reuses ordinary
word stores at one retirement. The probe does not resolve individual
beat timing or races with a running RSP. Other SDL/SDR targets outside
RAM and LDL/LDR outside RAM remain unsupported. Cached merge loads see the selected
bytes from the data cache. Cached stores merge into the selected line and
mark it dirty. Uncached RDRAM sees the prior bytes until writeback. The
[pinned SWL cache visibility probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs)
uses SW to dirty a line and a conflicting SWL to trigger writeback.

DIV, DIVU, DDIV and DDIVU put the quotient in LO and the remainder in HI
at retirement. Both word results sign-extend, including for DIVU. Signed
division truncates toward zero except for the disagreeing DIV sign bits
described above. Minimum signed dividend divided by -1
returns the original dividend as quotient and zero remainder. For a zero
divisor, the remainder is the dividend and the quotient is all ones
except for a negative signed dividend, which gives 1. These edge cases
follow the [nemu64-test VR4300 expectations](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/div.rs).
The test profile leaves multi-cycle division and HI/LO hazards outside its
retirement model.

The test coordinate gives each retired CPU instruction one nominal PClock.
Count wraps at 32 bits and initially increments on even guest ticks.
In direct diagnostics, writing Count preserves that phase. On a cold
cartridge, a Count write issued at tick T sets the low word immediately
and restarts the divider. The first increment is at T+4, then every two
ticks. With one tick per instruction, the next four reads see offsets
0, 0, 0, 1. This models the pinned [MTC0 readback probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs#L1391-L1451)
and [half-cycle calibration](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L162-L227).
The model applies the same rule to DMTC0 and advances the divider
through stalls. The probes do not separately establish DMTC0 timing,
pipeline overlap or the precise hardware interrupt edge at a write.

MFC0 reads Count and
Compare with sign extension and DMFC0 zero-extends each 32-bit value.
MTC0 and DMTC0 write the low word. Count is sampled before the instruction
retires. A cartridge MFC0 can retain a later value after an immediate
integer consumer as described below. An increment to Compare latches Cause.IP7. A Count write
neither raises nor clears the latch. A Compare write clears it. This gives ordered timer observation
for the test clock. MTC0 Status accepts IE, EXL, ERL and the eight mask
bits for interrupt controls in this profile. Between instructions, after
caller event/PC/budget stops are evaluated, IE with both EXL and ERL clear
and an unmasked pending Cause bit delivers `InterruptDelivered` at the general
vector without attempting the next instruction. A pending delay slot
records its branch in EPC and sets BD. Delivery clears Cause.CE and
keeps the pending bits for the handler to acknowledge through Cause or
Compare. An interrupt level alone preserves CE. This follows the
[pinned software interrupt cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/mod.rs#L345)
and [Compare signaling probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/compare.rs#L35-L61).
Executable bootstrap
vectors require the supplied diagnostic ROM described below. Direct tests
keep this boundary. Simultaneous hardware exceptions remain outside this
profile.

**Interrupt recognition after a COP0 write.** On the cartridge clock,
when a Status or Cause write changes interrupt eligibility from false to
true, let one instruction issue after the write stall. Retest the live
lines after its retirement and stalls. The register write is visible
throughout. A clear can cancel delivery, a second write that keeps the
request enabled cannot extend the delay, and a branch leaves a pending
slot for normal EPC and BD processing. A caller stop, refusal, Count
refill or held read preserves the delay. A synchronous exception clears
it. An interrupt first asserted by a device or Compare during the stall
retains the usual boundary.

In [Accu64 SYE1](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/rsp-execution.md#L2205-L2250),
both NTSC boots with MI.SP already pending retire the [first marker](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/src/fixture_sp_yield_eret.S#L229-L253)
after MTC0 Status enables IE. EPC points at the second marker with BD
clear. Across ERET with the two longest handler tails, EPC points to the
first return instruction. Keep ERET separate. The [Nemu software hazards](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/exception_instructions/mod.rs#L614-L749)
expect an immediate MTC0 Cause clear to beat delivery and one intervening
NOP to put the clear at EPC. Applying the same rule to DMTC0, timer
unmasking, other lines and different successor instructions is inferred
from the shared gate ([NEC U10504EJ7V0UMJ1](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf) §§6.3 and 14, Tables 19-1 and 19-2).
Near-edge assertion and the internal sampling stage remain unqualified.

The VR4300 reference accepts JALR when the source and link register
are the same, and BGEZAL when it uses RA as the condition source. JALR
latches the old target and BGEZAL samples the old source sign. The slot
observes the ordinary PC+8 link. An unaligned JALR target raises AdEL
on the subsequent fetch after the slot retires. MIPS IV restricts these
aliases because a branch retried after an exception may observe the new
register value. The [pinned JALR probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/jumps/jr_and_jalr.rs#L148-L216)
and [BGEZAL probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/jumps/conditionals.rs#L98-L146)
anchor the VR4300-specific behavior. The [pinned ares interpreter](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp)
agrees on source ordering for these two forms.

In the full CPU profile, a J, JAL, JR, JALR or non-likely relative branch
in a taken transfer's delay slot uses the outer target as its own delay
slot. That first outer-target word runs, then a taken inner transfer
redirects. A relative inner branch counts its displacement from the outer
target, and an inner link names the outer target plus four.
[Accu64 row 2320](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/cpu_flow_semantics.c)
checks this on silicon ([qualification](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/nemu-completion.md)):
J, JAL, JR and JALR outers crossed with J, JAL, JR, JALR, taken BEQ and
untaken BNE inners, with a wrong-base marker for the relative branch.
Rows 2323 and 2324 there also expect a JR in a JR's slot to redirect
across mapped pages, although their source comment still calls it ignored.
The [pinned Nemu J, JAL, JR, JALR](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/jumps/j_and_jal.rs)
and [BEQ and BGEZAL probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/jumps/conditionals.rs)
agree, including the untaken BEQ and BGEZAL of #391; their taken BGEZAL
fixes the displacement base at the outer target. The chained Nemu layouts
cannot tell this from an ignored inner jump, which Pinch64 modeled before.
An untaken inner branch continues one word past the outer target. That
is inferred: in both sources the lexical successor slides into the same
markers. BC1T and BC1F share the conditional path without direct evidence.

A likely inner branch in a taken transfer's slot follows the same rule
when it is taken. Untaken, it annuls the outer target's first word and
continues after it. The [newer BEQL probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/jumps/conditionals.rs)
check both under J and a taken BEQL. Other likely forms, their links and
other outer transfers are inferred. The annulled word is not fetched. The [jump matrix](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/jumps/jump_delay_matrix.rs)
there repeats the taken jump cases with distinguishable targets.

The displaced word runs with the inner transfer as its pending branch.
A synchronous exception there sets BD and saves the inner transfer's PC
in EPC, so a handler that returns to EPC restarts the inner transfer
without the outer one. [Four probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/jumps/delay_slot_exceptions.rs)
measure this for SYSCALL and BREAK, with J and a taken BEQ outside and J
and JAL inside. Address errors, TLB faults, Watch matches, traps and COP1
exceptions use the same entry; that is inferred. An interrupt or a
postponed Watch match on the displaced word is unmeasured and waits for
the next instruction. A third transfer or an ERET in a displaced slot
and a J or JAL whose outer target lies in another 256 MiB region than the
next PC stay unsupported.

After an untaken outer branch, the inner transfer owns the next word as
its slot. J, JAL, JR and JALR there jump and link the word after that
slot, in the [J and JAL](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/jumps/j_and_jal.rs)
and [JR and JALR probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/jumps/jr_and_jalr.rs).
The pending record cannot tell an untaken outer from a taken one whose
target is the next word, so a likely branch there acts as in a taken
transfer's slot. That case is inferred.

ERET in the slot of a J or a BEQ, taken or untaken, continues at EPC and
clears EXL. Other outer transfers are inferred. The outer transfer has no
further effect ([probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/exception_instructions/mod.rs)).

A non-likely relative branch can also execute in a full-profile delay slot
when the prior branch's recorded successor is the sequential next PC.
The [pinned Nemu BEQ and BGEZAL probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/jumps/conditionals.rs)
establish relative displacement from the scheduled outer successor and,
for linking forms, a link one word farther. The
[pinned split-page probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/cross_page_exec.rs)
exercises the adjacent case. Its +1 inner branch reaches the same endpoint
if it is skipped. The directed core test uses +2 to distinguish execution.
The inner branch owns the next slot and its restart PC in the reference,
following the [pinned ares pipeline](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/cpu.hpp),
[ares exception entry](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/exceptions.cpp)
and NEC §6.1. This adjacent EPC/BD behavior is verified in the emulator.
Other REGIMM link-source aliases remain uncovered.

#### Translation, caches and reservations

The 32-entry indexed TLB uses the architectural Index, PageMask,
EntryHi, and EntryLo0/1 fields. TLBWI, TLBR and TLBP operate on guest-installed
paired-page entries, including all standard masks from 4 KiB through 16 MiB.
The five low Index bits select an entry. A saved entry is global when both
G inputs were set, and TLBR returns that shared bit in both halves.
The staging registers store 30 EntryLo bits. Installation retains only
the supported 20 physical page number bits and the six attribute bits.
PageMask staging retains the written bits. TLBWI and TLBWR duplicate the
upper bit of each PageMask pair into the lower bit. The saved mask clears
the masked EntryHi bits on installation and is returned by TLBR. A
contiguous saved mask selects the page size. One matching VPN
and ASID or global tag selects the paired entry. Stores
require D. A valid page maps into the same physical bus used by direct
aliases, which retain priority. C=2 bypasses the cache. The other C
values select the cache, per NEC Table 5-6. Cached mappings currently
serve RDRAM. If a translation matches more than one installed entry,
including an invalid half, the CPU latches Status.TS and stops without
retiring or taking an ordinary TLB fault. The halted state survives a
snapshot. In the supplied-ROM profile an NMI clears TS and lets the
bootstrap handler repair the entries before retrying. This follows
NEC §§5.1, 6.3.5 and 6.4.6. A multiple-match TLBP result is unspecified
in the instruction description and remains unsupported. Noncontiguous
normalized masks support TLB installation and TLBR readback. A probe or
translation matching such a tag stops before effects because lookup and
translation through a noncontiguous mask remain unqualified. Indexed
reads of uninitialized entries still stop before effects. Hardware reset
entry contents remain unmodeled.
See NEC VR4300 U10504EJ7V0UM00 §5.3–5.4 and the
[pinned VR4300 TLB tests](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/mod.rs).

Random starts at 31 and descends by one per retirement, wrapping to 31
after it equals Wired, with six-bit arithmetic. Writes to Random are
ignored. Wired starts at zero and retains six bits. A Wired write takes
effect for Random after the following retirement, resetting the counter
to 31. This nominal reference behavior follows the
[pinned VR4300 Random cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs).
TLBWR uses the pre-instruction Random position and the TLBWI installation
rules. Random positions above 31 stop before TLBWR has any effect.
The manual and existing interpreter differ on bit 5 of the selection
when Wired exceeds 31. There is no qualification for this case or for
cycle-level TLB hazards.

The direct kernel and cartridge test profiles start with KSEG0 uncached.
MFC0 reads Config and MTC0 sets all three K0 bits and the stored CU bit
while retaining big-endian memory and the standard transfer pattern.
Only K0=2 bypasses the cache, as specified by NEC §5.4.6 Figure 5-16
and Table 5-6. A cacheable instruction fetch
in RDRAM uses the direct-mapped 16 KiB instruction cache. Its 32-byte lines
are virtually indexed by bits 13:5 and physically tagged by bits 31:12.
Uncached writes update RAM without changing an already cached line.

On cartridge, a resident KSEG0 instruction can overlap a cold instruction
fill with a write to the same line in installed, identity-mapped RDRAM.
Take the whole instruction line before the write publishes RAM. Use the
scheduled successor, including the target after a branch slot. A posted
KSEG1 SW also overlaps the line two words ahead in straight-line code
with a resident NOP or SW in between. For a dirty KSEG0 Hit Write Back D
or a dirty eviction by KSEG0 SW, only the immediate successor overlaps.
A hit keeps the existing line. The miss uses the ordinary RDP read
barrier, row update and fill charge at the writer. A stop after the
write can see new RAM, old instructions and an outstanding stall.

The [pinned uncached probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L475-L633)
execute the patch to word 8 from word 5 but see the old word from
6 or 7. [Eight consecutive writes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L953-L1022)
leave the last two words stale. The [dirty writeback probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L636-L870)
see the patch from word 6. See NEC §4.6.3 and §4.9. This models the
observed instruction bytes. The exact fill cycle, interrupt or DMA
overlap, other intervening operations and translated aliases remain
unqualified.

Modeled CACHE operations require word alignment and translate the operand
as a load. A misaligned operand takes AdEL before translation or cache
effects, using the normal BadVAddr, Context, XContext and EPC/BD rules.
See the [pinned CACHE address-error cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/address_error_exception/mod.rs#L437-L554).
Index Invalidate and Hit Invalidate use the virtual index. Hit Invalidate
also compares the physical tag. CACHE Fill I reads an entire RDRAM line
and installs it immediately.
Instruction-cache Index Invalidate, Index Load Tag, Index Store Tag,
Hit Invalidate and Fill accept a KSEG1 operand. The
[pinned I-cache maintenance cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L1085-L1190)
and [Index Store Tag case](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L1369-L1460)
use uncached pointers for these operations.
Hit Write Back I writes the full matching valid instruction line to RAM.
A miss leaves RAM unchanged. An uncovered cache operation stops before
changing a cache line. Cache fills for uncovered instructions or
uncovered data accesses are reverted at
the unsupported boundary. See NEC §5.4.6, §11.2–3 and the
[pinned uncached-patch probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/icache_functional.rs).

On cartridge, Index Invalidate I executing from cached KSEG0 outside
a delay slot can invalidate its own line. The next sequential word
within that line has already been fetched. It executes once from the
retained bytes. The invalid tag takes effect immediately and later fetches
use the usual cache lookup. A refused step keeps the word for retry.
Exception or interrupt entry discards it. The [pinned self-modification
probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L875-L947)
see the old word at 7 after invalidating at 6, the new word at 7 after
invalidating at 5 and fresh bytes across the line boundary. Extending the
same-index rule to an alias with a different tag is an inference. A
retained store or writeback lacks a resident line and does not trigger
the overlapping fill above. That combination remains unmeasured. Hit
Invalidate, translated code and exact pipeline timing remain unqualified.

MFC0 sign-extends TagLo and DMFC0 zero-extends it. MTC0 and DMTC0
retain all 32 low bits of TagLo, following the pinned VR4300 readback test.
TagHi reads zero and ignores writes. The direct profiles initialize TagLo
to zero. Instruction-cache Index Load Tag packs the indexed physical
tag into bits 27:8 and puts validity in bit 7. Index Store Tag sets the
indexed tag and uses the high PState bit as validity. PState 00 and 01
read back as 00, and 10 and 11 read back as 10. It retains the indexed
instruction bytes and ignores reserved fields. Index Invalidate stores the
translated operand's physical tag and clears validity, including when
the selected line is already invalid. Hit Invalidate clears validity
only on a matching tag and preserves the tag. Both keep the line bytes.
See the [pinned I-cache invalidation cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L1255-L1340).
Index tag operations translate as loads, select the virtual index
without comparing physical tags. The behavior of 01 and 11 follows the pinned directed expectations for the
encodings NEC leaves undefined on the instruction cache. See NEC §5.4.8
and CACHE instructions, the
[pinned COP0 tag probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs)
[I-cache tag probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/icache_cache.rs),
and the [four-state Index Store Tag case](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/icache.rs#L1369).

Aligned integer and COP1 data transfers through cacheable RDRAM use the
separate 8 KiB write-back, write-allocate data cache. Its 16-byte
lines use virtual index bits 12:4 and physical tag bits 31:12. Eviction
writes a dirty line to the RAM address reconstructed from its own tag and
page offset. Hit Write Back writes a dirty line and keeps it valid and
clean. Hit Invalidate clears validity. Hit Write Back Invalidate writes a
dirty line and clears validity. All three leave a missed line alone.
Aligned Hit Write Back D through a direct KSEG1 alias of installed RDRAM
uses the same virtual index and physical tag. This follows
[pinned ares dispatch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L120-L127)
and its [dirty-hit operation](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L232-L242).
The [NEC manual, p. 402](https://static.wikitide.net/n64wiki/5/55/VR4300-Users-Manual.pdf#page=402)
leaves CACHE in uncached areas undefined. This compatibility choice covers
only operation 0x19 on that alias and makes no console accuracy claim.

Index Write Back Invalidate instead selects the line by virtual index.
It writes back a dirty valid line to its stored physical address and
invalidates either a dirty or clean valid line. The invalidation
commands preserve the hidden dirty latch and line data. A direct uncached
KSEG0, KSEG1 or XKPHYS operand also selects the index, as in the
pinned ares comparator. The pinned Nemu index probe shows
that a clean line leaves a newer RAM value intact, even though the
NEC CACHE table describes a writeback for every valid line.
Data-cache Index Load Tag uses the translated virtual index and exposes
the stored physical tag in bits 27:8. Valid clean and dirty lines both
read PState 11. Invalid lines read 00. Index Store Tag installs the
physical tag and sets validity from PState bit 1. The old payload and
hidden dirty latch remain available even after temporary invalidation.
Tag load and store operate locally on the cache and permit tags without
installed RDRAM, as in the pinned Nemu unused-bit readback probe. An
actual dirty writeback stops before changing the line or RAM if the
modeled bus cannot handle it. An unanswered write on an active RDRAM bus
still takes the defined missing-chip path. The tag operations require
cacheable operands. Create
Dirty Exclusive preserves
a hit. On a miss it writes back a dirty valid victim, retags the old
payload without a refill, and clears the hidden dirty latch. An ordinary
store then marks the line dirty. The [pinned Nemu D-cache probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/dcache.rs)
distinguish the hidden state through subsequent writeback. The payload
retention follows the [pinned ares cache operations](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp).
NEC's Create Dirty Exclusive description instead assigns dirty in all
cases. The reference follows the directed writeback evidence.

Uncached access and physical inspection see RAM, including writes from
eviction or cache maintenance. Two virtual indices can cache independent
copies of one physical line. Their writebacks still use the same physical
address, as in the pinned CacheLineIndexPtagConflict probe. Additional
CACHE operations and physical cache transfer timing remain uncovered. See NEC §11.2–5, the CACHE operation table,
the [pinned D-cache visibility probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/dcache_cache.rs),
the [pinned mapped-alias probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cache/dcache.rs),
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp)
and [Gopher64](https://github.com/gopher64/gopher64/blob/f92a65bf9908401e74e47b90649e0737e71b29f3/src/device/cpu_instructions.rs).

Between requests, `Machine::load_for_host` and `Machine::store_for_host` give
host features such as cheats aligned 1, 2, 4 or 8 byte access to installed
RDRAM. A load reads the line that holds the physical address (its KSEG0
index first, then the alias index), otherwise RDRAM as the RDRAM interface
returns it. A cached store writes every holding line and marks it dirty. On a
miss it writes RDRAM instead of allocating, so the program's later loads see
the same value without an eviction. An uncached store writes RDRAM and leaves
a holding line stale. RDRAM writes join the renderer's written-page record.
Neither takes guest time or changes RI row state or the I-cache.

Covered CACHE operations use the canonical translation and cache effects,
including the current aliases and before-effect device and address checks. The
[pinned split-page probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/cross_page_exec.rs)
use I-cache Index Invalidate and D-cache Index Write Back Invalidate on
uncached TLB mappings to installed RDRAM. These operations still select a
virtual index. A dirty D-cache writeback uses the selected line's old
physical tag, as in the pinned ares CACHE comparator.

LL and LLD on RDRAM use the translated cache or uncached memory view,
latch LLBit, and write physical bits 31:4 to LLAddr. LL sign-extends the
loaded word. SC and SCD return 1 and store through that view when LLBit
is set. They return 0 without accessing cache data or RAM when LLBit is
clear.
The reference translates and checks alignment before testing LLBit,
as in the NEC SC/SCD operation descriptions. The pinned ares and Gopher64
interpreters test the bit first. LLAddr is writable diagnostic state
independent of LLBit. The direct profile starts both fields at zero,
and ERET clears LLBit while retaining LLAddr.
The reference and integer IR paths use the same linked memory effect.

The pinned Nemu test observes SC succeeding to a different physical
line from LL. NEC leaves this case undefined. The direct profile
follows that test's LLBit-only store rule. The reference also retains
LLBit across guest CACHE invalidation and intervening misses, matching
the pinned ares and Gopher64 interpreters. NEC mentions a reset on
cache invalidation without specifying the mechanism and leaves
success after intervening misses unguaranteed. Reservation behavior
across those boundaries and external device interactions remains
unqualified. The [pinned Nemu reverse-endian linked probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/endian_re/mod.rs)
checks uncached RDRAM loads and conditional stores with the same linked
and byte-lane behavior as cached RDRAM. NEC leaves uncached linked
accesses undefined. The uncached path covers installed RDRAM with MI
Repeat and Upper modes inactive. Reference and integer IR retire
canonical SYNC without a memory or cache effect, as
specified for the in-order VR4300. Pending device events retain their
scheduled retirement boundaries. See NEC §5.4.7 and the SYNC, LL/LLD,
SC/SCD and ERET operation
descriptions, the
[pinned LL/SC tests](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/ll_sc.rs),
[COP0 LLAddr readback](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/mod.rs),
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp)
and [Gopher64](https://github.com/gopher64/gopher64/blob/f92a65bf9908401e74e47b90649e0737e71b29f3/src/device/cpu_instructions.rs).

In the BEV-clear profile, a first TLB miss selects the 32-bit refill vector
at `0xFFFFFFFF80000000` or the 64-bit XTLB vector at `0xFFFFFFFF80000080`.
The faulting mode's KX, SX or UX bit selects the vector before the
exception sets EXL, even if the faulting address fits 32 bits. Invalid and
modification faults and a miss under EXL select the general vector. TLB
faults update BadVAddr, Context, XContext and EntryHi, retaining the PTE
bases and current ASID. They clear Cause.CE, matching the zero readback
in [the pinned TLB guest probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/exceptions.rs).
[Pinned ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/exceptions.cpp#L16-L45)
also clears a previously nonzero value, which NEC leaves undefined.
The faulting instruction leaves the GPRs and RAM unchanged and does not
retire. `TlbFaultDelivered` returns before the first handler
instruction, with the same EPC/BD rules as other exceptions. A guest can
write the missing entry in the refill handler and retry via ERET.
An instruction fetch in a branch delay slot uses the translation of
the slot's own virtual page. The odd half of a pair can use a
noncontiguous physical frame even when the branch is the last word of
the even half. If the odd half is invalid, the slot fetch sets
Cause.BD and records the branch in EPC. The general handler can repair
the pair and ERET reexecutes the branch before fetching the slot again.
The [pinned VR4300 split-page probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/cross_page_exec.rs)
cover the successful fetch in both address widths. NEC §§6.3.7 and
6.4.8 and the ERET instruction description specify the fault and restart.
Status.KX enables the 64-bit kernel map. The existing TLB covers xkuseg,
xksseg, xkseg and the compatible mapped segments. XKPHYS bypasses the TLB
and uses the low 32 bits as the physical address. Its cache attribute 2
bypasses caches. Other attributes use the existing RDRAM caches. Holes
between these segments and bits above physical bit 31 in XKPHYS deliver
address errors. ERL still directs low 2 GiB accesses to uncached physical
memory. EPC retains all 64 bits through MTC0/DMTC0, sign-extends its low
word on MFC0, and reads in full on DMFC0. The handler can return to
extended code via ERET.

Status.KSU selects kernel, supervisor or user mode. Preserve the reserved
encoding 3 on writes and exception entry. In the
[Accu64 ID 1529 NTSC probes](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/docs/qualification/cpu.md#L1508-L1533),
cached mapped code continued after the write, but a KSEG0 LW raised AdEL.
The probes check the low 32 bits of BadVAddr and do not distinguish user
from supervisor mode. Pinch64 follows the
[ares mode decoder](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/context.cpp#L1-L45)
and uses user rules for encoding 3, including UX and RE. EXL or ERL gives
kernel access for any KSU. ERET resumes with the resulting effective mode
after clearing the relevant level.

Status.RE selects reverse endian for user mode. Aligned RDRAM fetch and
data paths check the original virtual address before translating and
steering the physical lane with
`address XOR (8 - width)`. The existing byte order within each aligned
value and the underlying cache bytes stay big-endian. This covers word
fetches, aligned integer and COP1 data, and cached linked transfers.
Partial word and doubleword instructions steer the original byte lane
with XOR 7 before applying the existing left or right merge.
Kernel and supervisor accesses retain normal lanes, including exception
handler fetches while RE remains set in Status. RE device accesses
retain a precise unsupported boundary. See NEC §9.3.4 and the
[pinned VR4300 reverse-endian guest probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/endian_re/mod.rs).

User accesses use the mapped
low segment. Supervisor also has the mapped `0xFFFFFFFFC0000000` through
`0xFFFFFFFFDFFFFFFF` segment and, with SX set, `0x4000000000000000`
through `0x400000FFFFFFFFFF`. UX and SX extend the low virtual segment
to 40 bits. In 32-bit addressing, virtual addresses with bit 31 set must
sign-extend it. Protected accesses raise AdEL or AdES before TLB lookup.
In user and supervisor modes, a clear CU0 raises CpU with CE=0 on COP0
and CACHE before instruction operand effects. Integer doubleword opcodes
and doubleword moves between CPU and coprocessor registers require an
extended mode outside the kernel. LDC1 and SDC1 are available in both
address widths. The instruction gates follow the NEC descriptions where
the [pinned ares interpreter](https://github.com/ares-emulator/ares/tree/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu)
does not apply those restrictions. See NEC §§5.2.1–4, §6.3.5, §§6.4.7,
6.4.12–13, the instruction descriptions, and the
[ares address map](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/memory.cpp).

<a id="narrow-addresses"></a>
With 32-bit addressing and bit 31 clear, the upper half selects no address
error. Kernel and supervisor accesses match the full address, so EntryHi
bits 63:62 and 39:13 take part and bits 61:40 don't. User accesses, and
those under the reserved KSU=3, match the low word alone. After such a user
fault, BadVAddr keeps bits 61:40 and 31:0 of the address, while Context,
XContext and EntryHi describe the low word. Other faults record the full
address. The [upper-bit probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/address_error_exception/mod.rs),
[privilege probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/privilege/mod.rs)
and [kernel fetch probe](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/tlb/exceptions.rs)
measure LW in every mode, and SW and an instruction fetch in kernel mode.
They read the fault registers in user mode only. The same rules for other
accesses, CACHE and the fault registers under KSU=3 are inferences, as are
the full-address fault registers in kernel and supervisor mode. With ERL
set, such an address stops as unsupported because nothing measures it.

MFC0 reads 32-bit translation fields. DMFC0 reads BadVAddr, Context,
XContext and EntryHi at full width. Context, XContext and EntryHi accept
their defined writes from MTC0/DMTC0. See NEC §6.3.1, §6.3.9 and
§6.4.8 and the [pinned exception cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/exceptions.rs).
DMTC0 keeps the same 30 EntryLo0/1 bits as MTC0, and DMFC0 returns them
zero-extended, following the [pinned 64-bit EntryLo masking cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb/mod.rs).
DMFC0 reads the six-bit Random and Wired values zero-extended. DMTC0 to
Random drives the write latch and leaves the countdown alone. The
[individual timing cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L767-L849)
exercise these transfers without checking the data. NEC chapter 16 leaves
doubleword moves on 32-bit registers undefined. The model uses the word
fields above, consistent with [ares register reads](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-scc.cpp#L1-L33),
[write latch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-scc.cpp#L134-L144)
and [doubleword dispatch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-scc.cpp#L271-L286).
Random still follows the retirement sequence above. Doubleword moves
of Index and PageMask and DMTC0 to Wired stop as unsupported.

The in-memory snapshot includes the COP0 state. Its fingerprint uses the
M0 field order with tag `pinch64/kernel-test-state/v20` plus a zero byte and
appends BadVAddr (u64), Status (u32), Cause (u32), EPC and ErrorEPC
(u64 each), Count offset (u32), Compare (u32), WatchLo (u32),
WatchHi (one byte), the postponed Watch (one byte: 0 none, 1 load, 2 store,
then its address as u64 when present), PErr (one byte), the COP0 write latch (u64), HI (u64) and LO
(u64), all big-endian. The offset is relative to the low
32 bits of floor(ticks / 2), the guest time in nominal ticks. The TLB follows with Index (u32), Random,
Wired and any pending Wired value (one byte each, pending absent as ff),
then the staged entry in EntryHi, EntryLo0, EntryLo1 and PageMask order (BE u64
and three BE u32s). Each slot in index order has a one-byte presence flag
and, if present, the entry in the same order. Context and XContext follow
as two BE u64s, then the 32 raw COP1 registers as BE u64s in index order
and FCSR (BE u32). The raw COP2 latch follows (BE u64), then Config and
LLAddr (BE u32 each), LLBit
(one byte) and TagLo (BE u32). Each indexed instruction cache line
contributes a Valid byte, its physical tag (BE u32), and 32 guest-order
bytes. The reference includes invalid instruction lines because the
guest can inspect their tag or make their bytes visible by updating
their state. Each data-cache line follows in index order with a Valid
byte, physical tag (BE u32), Dirty byte, and 16 guest-order bytes.
These fields include invalid lines because a later tag write can expose
their payload and dirty state. An unallocated cache encodes like 512
reset lines.
Snapshots preserve both caches and every register, including unused odd
registers under the FR-clear view.

### Supplied bootstrap diagnostic ROM

A bootstrap CPU test can supply exactly 0x7c0 bytes in guest byte order.
The core starts at `0xFFFFFFFFBFC00000` with Status.BEV and Status.ERL set.
The test uses the existing kernel RAM window, deterministic register
defaults, and an immutable PIF ROM at physical `0x1FC00000` through
`0x1FC007BF`. Uncached aligned word fetches and loads can use the image.
PIF RAM begins beyond the image and remains outside the supplied ROM
profile. The loader requires no bundled console firmware.

With BEV set, first TLB misses use `0xFFFFFFFFBFC00200` in 32-bit
address mode or `0xFFFFFFFFBFC00280` in 64-bit address mode. General exceptions use
`0xFFFFFFFFBFC00380`, including nested TLB faults and delivered interrupts. Clearing BEV restores the normal vector base. These
addresses follow NEC VR4300 Tables 6-3 and 6-4 and the
[PIF ROM mapping](https://n64brew.dev/wiki/Memory_map?oldid=5763).
This is a test entry into the supplied bytes, without live PIF/CIC
exchanges, reset button behavior, or normal cartridge launch.

`deliver_bootstrap_nmi` delivers one NMI at the caller's current
instruction boundary in the supplied-ROM test. It saves the next PC in
ErrorEPC, using the branch PC when its delay slot is pending. Entry
consumes that pending slot, sets Status.BEV, ERL and SR, clears TS and
sets the PC to `0xFFFFFFFFBFC00000` before any handler fetch. IE, EXL
and a prior ERL do not mask the event. EPC, Cause, caches, memory and
the retirement position retain their previous values. An executable
handler can read ErrorEPC and return via ERET. Software can set or
clear SR through the existing Status transfers. The stored Status and
ErrorEPC fields also retain the entry across snapshots.

NEC §§6.3.12 and 6.4.6 and Figure 6-16 specify the branch restart and
SR behavior. The [pinned ares NMI code](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/exceptions.cpp)
uses the same vector and ERL entry, clears SR, and captures the current
PC. The reference follows the NEC definitions for those differences.

Snapshots share the test ROM and include the CPU state and RAM. The
diagnostic fingerprint uses the kernel field order with the distinct
`pinch64/bootstrap-test-state/v6` tag and the ROM bytes appended in
address order.

### Cartridge IPL3 handoff

The cartridge core implements the cold IPL2 handoff for the retail
cartridge CIC families and 5167. IPL2 computes a six-byte checksum over normalized
ROM bytes `0x40` through `0xfff` with the CIC's seed and compares it with
the value the CIC reports. `start_cartridge_ipl3` tries each supported
family before constructing a machine and passes the matching seed to IPL3
in `s6`:

| `CartridgeCic` | Seed | IPL2 checksum |
|---|---|---|
| 6102 and 7101 | `0x3f` | `a536c0f1d859` |
| 6101 | `0x3f` | `45cc73ee317a` |
| 7102 | `0x3f` | `44160ec5d9af` |
| 6103 and 7103 | `0x78` | `586fd4709867` |
| 6105 and 7105 | `0x91` | `8618a45bc2d3` |
| 6106 and 7106 | `0x85` | `2bbad4e6eb74` |
| 5167 | `0xdd` | `083c6c77e0b1` |

The values come from the
[pinned ares CIC table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cic/cic.cpp)
and [PIF-NUS checksum information](https://n64brew.dev/wiki/PIF-NUS?oldid=5759#Checksum_Information).
IPL2 runs from SP IMEM and enters IPL3 through `t3`, so the handoff
leaves `t3` at the IPL3 entry `0xffffffffa4000040` and `ra` at
`0xffffffffa4001550`, as the
[mupen64plus boot ROM HLE](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/bootrom_hle.c)
does. The X105 IPL3 reads its own words through `t3` before setting it.
The rest of each family's boot differences are guest IPL3 code. The
television type still comes from the cartridge header, as below. The
explicit `start_ntsc_6102_ipl3` and `start_pal_7101_ipl3` entries accept
only the 6102/7101 checksum. A mismatch returns the checksum computed
with seed `0x3f` and starts no code. 64DD and Aleck64 seeds are not
cartridge boot variants here. 5167 is the chip of cartridges converted from
64DD disks. Some translation patches use its IPL3, which decrypts its
second stage with the seed.

A 6105/7105 boot also answers the PIF challenge. After boot terminates,
an RD64B with control bit 1 set clears the bit and replaces the 15
challenge bytes at PIF RAM `0x30` through `0x3e` with the X105 response,
instead of running Joybus. The read requires a complete written frame, as
a Joybus read does. Before termination the read returns PIF RAM
unchanged, as in the
[pinned SM5 PIF model](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c).
The response follows X-Scale's algorithm in the pinned ares
`CIC::challenge` and mupen64plus `n64_cic_nus_6105.c`. The read completes on
the normal RD64B schedule rather than waiting for the serial CIC
exchange. As in the SM5 model, the CIC timeout nibbles stay out of
PIF RAM. The Joybus
layout survives the challenge. Other CIC
families refuse the request as an unsupported access.

`start_cartridge_ipl3` selects PAL for the normalized ROM destination
codes `D`, `F`, `H`, `I`, `L`, `P`, `S`, `U`, `W`, `X`, `Y` and `Z`.
Pinch64 selects Brazilian PAL-M (MPAL) for destination `B`. Other
destinations use the NTSC default. An `ED` homebrew header with
the region-free flag also uses that default. The ordinary revision byte
does not override its destination. The [ROM header definition](https://n64brew.dev/wiki/ROM_Header?oldid=5943)
identifies `B` as Brazil. The PAL list follows the [pinned ares region mapping](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp).
That revision of ares maps Brazil to NTSC. Selecting PAL-M for Brazil
is Pinch64’s automatic hardware policy.

`start_cartridge_ipl3_with_save` uses the same region and authentication
path. After authentication, it accepts raw committed bytes for a supported
save type selected by the normalized `ED` header or the recognized retail
board. The exact capacities are
512 bytes or 2 KiB for EEPROM, 32 KiB, 96 KiB or 128 KiB for SRAM,
and 128 KiB for FlashRAM.
Wrong sizes and declarations without a supported device fail before a
machine starts. ROM normalization does not reorder save bytes. The same
committed-byte accessors used by the direct-test profile let a caller export
storage for a later cold launch. Device registers and pending operations
start in their cold state. The caller owns any file I/O. See the
[homebrew save declaration](https://n64brew.dev/wiki/ROM_Header?oldid=5943).

The production IPL3 EEPROM cases copy controller reply bytes into the
last EEPROM block. They restore while programming is pending, then import
the committed record into a new cold machine. The restarted guest reads
the saved reply and skips polling the controller and programming the block.

A matching cartridge contributes the PI Domain 1 timing fields from its
header. The core copies the authenticated IPL3 bytes to SP DMEM at offset
`0x40` and starts CPU execution at `0xFFFFFFFFA4000040`. Status starts
with CU0, CU1 and FR enabled and Config selects cacheable KSEG0. The
boot arguments specify a cartridge, cold reset, the identified family's
seed and the PIF version flag. The NTSC entry supplies television type 1
and the PAL entry supplies type 0. PAL-M supplies type 2. The CPU stack pointer starts at
`0xFFFFFFFFA4001FF0`, `t3` and `ra` hold the IPL2 values above, and
guest time starts at this handoff. Other volatile GPRs, DMEM
below offset 0x40 and IMEM past its first eight words start at zero in
this profile. Those eight words hold the IPL2 instructions that hardware
leaves at `0xA4001000`. The X105 IPL3 decrypts its RSP code with them. See
the [owner-approved firmware exception](DEPENDENCIES.md#ipl2-imem-residue-owner-approved-firmware-exception).

The handoff also carries the [stopped VI register values](#cartridge-video-interface)
into guest execution. The direct cartridge test profile skips this step.

The handoff exposes the initialized zero word at PIF RAM offset `0x3C`.
Guest code can set control bit 3 in that word to terminate cold boot.
The pending SI write completes on its normal boundary, clears the command
and records that PIF entered its running phase. A WR64B can set both the
Joybus configure and boot termination bits. Joybus transfers also remain
available in the waiting phase.
In the running phase bit 3 is a Joybus flag, not a command. The SI write
stores it with the control byte, and RD64B returns it. Joybus configuration
clears only bit 0, including when the same write sets bit 3. The direct
cartridge test profile starts in the running phase. The SM5 reconstruction tests the flag only with bit 2, which stays
unsupported. The [pinned ares HLE](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp)
also ignores it after termination. The other PIF RAM words become visible
as the guest initializes them. The [pinned SM5 reconstruction](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c)
zeroes external RAM, clears the checksum command before the waiting phase
and clears the command at termination. The pinned ares comparator leaves
earlier checksum command bits until termination. The reference follows
the SM5 reconstruction for the initial word. The words below offset `0x24`
read as zero before the guest writes them. This is inferred: the PIF zeroes
its RAM, and boot uses it only from the CIC seeds there on. Later unwritten words stop the load. The boot watchdog and live
CIC exchanges remain outside this profile.

The handoff shares the existing cartridge CPU, memory, PI and snapshot
state. The libdragon fixture reads the cold RI selector, programs AutoCC,
waits and applies the automatic source through RI_CURRENT_LOAD. Guest
code enables RX/TX, writes reset and standard mode with its wait loops,
and broadcasts RDRAM Delay using a 16-byte MI repeat. The callback polls
SP DMA and starts a full-bank IMEM clear from above installed RDRAM.
The boot code broadcasts DeviceId, Mode and RefRow, finds and enables
the first chip, and reads its Mode register. The bounded fixture next
reaches an uncovered store that programs the chip current.
The boot protocol's serial PIF/CIC exchanges, analog RDRAM calibration,
later boot stages and normal frontend launch are separate. See
[N64brew IPL stages](https://n64brew.dev/wiki/Initial_Program_Load?oldid=5596),
[PIF boot and CIC data](https://n64brew.dev/wiki/PIF-NUS?oldid=5759),
[ares PIF version handling](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp),
the [Mupen64Plus boot handoff comparator](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/bootrom_hle.c),
and the [libdragon fixture provenance](../crates/pinch64-core/tests/fixtures/README.md).

#### Brazilian PAL-M console

**Documented software behavior.** The
[MPAL PIF disassembly](https://github.com/decompals/N64-IPL/blob/928f59089c18a95cbffa59938a18fa6032c5d78c/src/pifrom.s#L134-L177)
sets `s4` to [OS_TV_MPAL (2)](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/include/PR/os_system.h#L57-L61)
and ORs 4 into the version bit in `s7`.
[IPL3](https://github.com/decompals/N64-IPL/blob/928f59089c18a95cbffa59938a18fa6032c5d78c/src/ipl3.s#L889-L905)
and the [libdragon COMPAT fixture](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/ipl3.c#L357-L375)
publish those as osTvType and osVersion at physical 0x300 and 0x314.
[System initialization](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/src/os/initialize.c#L109-L115)
reads osTvType to select the SDK
[48,628,316 Hz clock](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/include/PR/rcp.h#L576-L578).
[VI initialization](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/src/io/vi.c)
also reads osTvType and chooses [MPAL LAN1](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/src/vimodes/vimodempallan1.c#L15-L28).
[osAiSetFrequency](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/src/io/aisetfreq.c#L40-L65)
uses osViClock to choose a divisor and writes one less to DACRATE.

**Model and inference.** The header chooses a virtual console. Real IPL2
gets its type from the console. With the existing PIF bit of 1 the MPAL
version is 5. Preserve the existing NTSC and PAL version of 1 even though
the PAL disassembly also sets high bits. Keep the shared IPL2 residue and
return address approximation. Guest programming controls the actual cadence.
Under the line model below, LAN1 has 263 lines, 262 of 3090 clocks and a
leap line of 3097 once and 3098 four times per five fields. That gives
486,283,160 / 8,126,778 fields per second. AI divides the same oscillator
by DACRATE + 1. The paused player shows the active console beside memory.
State loading compares both stored clocks. Movies and room contracts use
`mpal` alongside the unchanged `ntsc` and `pal`. A previous destination B
run recorded as NTSC cannot resume as MPAL. Existing build checks still apply.

**Evidence limits.** The authored tests observe emulator registers, guest
RAM, cadence and audio. No physical MPAL measurements, analog color output,
retail game or MPAL-specific boot residue are qualified here.

### Supported cartridge boot variants

This is the M2-02 statement of what normal boot supports. Normal boot
means the authenticating `start_cartridge_ipl3*` and
`start_shared_cartridge_ipl3` entries, and `CartridgeSession`, which builds
on the shared entry, except for games with
[changed boot code](#changed-boot-code) in the player. The cartridge's own IPL3 runs after the
[IPL2 handoff](#cartridge-ipl3-handoff). No console firmware file is
needed; the boot embeds only the eight owner-approved IPL2 IMEM words.
The fixed `start_ntsc_6102_ipl3` and `start_pal_7101_ipl3` entries are
test conveniences. The direct-load (`load_cartridge_test_program*`) and
supplied-ROM (`load_bootstrap_test_program`) entries are diagnostics and
never count as retail boot compatibility.

| Area | Supported | Not supported or not qualified |
|---|---|---|
| Image | z64, v64 and n64 byte orders with the standard PI timing word, 4 KiB to 252 MiB. Identity is the SHA-256 of the normalized image. | Other first words, shorter or larger images and partial swap units are refused (`CartridgeImageError`). |
| Boot chip | CIC 6101, 6102/7101, 6103/7103, 6105/7105 (with the PIF challenge), 6106/7106 and 5167 (64DD conversion cartridges), identified by IPL2 checksum. | 7102 is accepted on its published checksum only, with no real image tested. 5167 is tested with two private translation patches, not with a console capture. Live serial CIC exchanges and the boot watchdog are not modeled. Aleck64 seeds are not supported; the iQue Player is a different console. A 64DD IPL boots a console with no cartridge (see the 64DD paragraph below), not a cartridge. |
| Boot code | Retail IPL3s of those families, and libdragon's production and compatibility IPL3s (both signed for 6102/7101). | Other IPL3s boot only if they reproduce a supported checksum; otherwise `Ipl3BootError::ChecksumMismatch`. The standalone player alone [makes an exception](#changed-boot-code). |
| Region | NTSC, PAL or Brazilian PAL-M by the header destination code, as listed in the [handoff](#cartridge-ipl3-handoff). An ED header can declare region-free, which boots NTSC. | Analog video encoding. |
| Memory | 4 MiB, or 8 MiB with the Expansion Pak, chosen at cold boot (`Machine::install_expansion_pak`). In the standalone player and libretro, Auto installs the Pak unless an ED header declares it unused. The core entries, `CartridgeSession::boot` and headless default to 4 MiB. | Changing memory without a cold boot. |
| Save board, ED header | 4 and 16 Kibit EEPROM, 32 KiB SRAM, banked 96 KiB SRAM, linear 128 KiB SRAM (SummerCart64 wiring), Matsushita FlashRAM, Joybus clock (bit 0 of `0x3F`). | Exact flashcart write and commit timing. |
| Save board, retail | EEPROM, 32 and 96 KiB SRAM and FlashRAM (Matsushita, or MX29L1100 for eight game IDs) from a table taken from ares and keyed by header game ID, and by region and revision for a few IDs; the clock for game ID `NAF`. An unlisted `C` ID (a cartridge that a 64DD disk can expand) stands for the `N` ID of the same game, which is Pinch64's own inference and not in ares. | The table is a header inference, not identity-scoped: hacks that keep a retail ID inherit its board. FlashRAM of unknown model assumes Matsushita. Unlisted IDs get no save device. |
| EEPROM mode | Timed by default: an accepted block programs for the [documented upper bound](#cartridge-si-eeprom-and-controller-pak) while the chip answers busy. Buffered only by explicit choice for ED-declared EEPROM. | Measured retail and flashcart commit times. |
| Board timing | Modeled PI, SRAM and FlashRAM timing. | 32 KiB SRAM aliasing follows ares, with no board probed. ROM reads past the image end are unprobed ([#384](https://github.com/boburning/pinch64/issues/384)). FlashRAM times are approximate published figures (upper bounds for Matsushita), not measurements. Development boards (IS-Viewer 64, SummerCart64) are separate host choices. |

<a id="changed-boot-code"></a>
**Changed boot code.** Some hacks and translation patches change the IPL3,
usually to turn off its check of the game's checksum. No supported CIC accepts
the result, and a console with one stops. The standalone player starts it
anyway, as it does an image for an unsupported CIC or a damaged IPL3, with the
seed and handoff of a 6102 (a 7101 on a PAL console), through
`CartridgeSession::boot_image_to_play`. This is a deliberate exception to
console behavior, for games that a supported CIC does not accept and only for
them. Such a run never counts as normal boot or as evidence that a game works on
a console, and a game made for
another family can miss something, such as the 6105 challenge. The bytes, their
SHA-256 and the saves keyed by it are unchanged, and the player and its report
say that the boot code is changed or damaged. The other core entries, headless,
libretro, the older desktop frontend and the games folder scan still refuse these images. An IPL3 that a CIC accepts
but that stops because the header checksum is wrong still stops
([#2117](https://github.com/boburning/pinch64/issues/2117)).

**Evidence.** In `crates/pinch64-core/tests/cartridge_ipl3.rs`, authored
guests boot through normal boot on the redistributable libdragon IPL3s and
read committed saves after a cold restart: SRAM on the compatibility IPL3
(`check_sram_cold_restart`, all three sizes), EEPROM and both FlashRAM IDs
on the production IPL3 (`check_eeprom_cold_restart`,
`check_flashram_cold_restart`). The guest reads the silicon ID, polls the
chip and reads the page at its model-specific address. This covers ED
FlashRAM, the retail table's unknown-model fallback (NMQ), and MX29L1100
(NZS). The headers are test inputs, not verified retail revisions.

On the owner's 416 private images (Windows, `ac1193d`, 4 MiB, no input,
900 rendered fields, aggregates only), 413 passed CIC identification:
6102/7101 366, 6103/7103 23, 6105/7105 19, 6106/7106 3, 6101 2. The 3
refused images are translation patches with modified IPL3s. No retail
image stopped the emulator within 900 fields; this is not a rendering
claim. The 29 halted hacks and homebrew all ran 890 to 894 fields without halting with the Expansion Pak
([#39](https://github.com/boburning/pinch64/issues/39#issuecomment-7679303408)).

In the library save sweep (`fc7cc89`, WSL2, 600 fields,
`--expansion-pak`), all 74 images that wrote their save started again
from the written bytes and stopped the same way. This shows the bytes
were imported, not that each game read them
([#27](https://github.com/boburning/pinch64/issues/27#issuecomment-7560245150)).
Super Mario 64 earned a star, saved it and showed it after a cold reopen
in the Windows Qt player
([#31](https://github.com/boburning/pinch64/issues/31#issuecomment-7732824199)).

**Known save limit.** Homebrew that issues EEPROM writes and reads while
the chip is busy loses data in Timed mode. JUIC'N 64 v1.0 shows it. By
default its new score does not rank, or the table is left with a bad
checksum (`compatibility.json`: `juicin-ntsc-qt-ranked-timed`,
`juicin-ntsc-ranked`). Opened buffered, it keeps a new first place across
a fresh process (`juicin-ntsc-qt-ranked-buffered`). The owner
[chose an explicit option](https://github.com/boburning/pinch64/issues/27#issuecomment-7679948035)
over automatic switching or title rules. Whether real chips reject those
writes is unmeasured.

**Inputs for the [M4-01 resolver](#automatic-hardware-configuration).**
All of these work before a machine starts.

- `pinch64-core`: `CartridgeImage::check_layout` and `from_bytes`
  (format and identity), `CartridgeCic::identify` (CIC family),
  `CartridgeImage::boot_television` (PAL or PAL-M destination, region-free ED or
  NTSC default), `CartridgeImage::save_board` (device, capacity, FlashRAM
  model where applicable, and ED declaration or retail header hint),
  `CartridgeImage::supports_buffered_eeprom` and
  `CartridgeImage::has_joybus_clock`. These use the normal boot rules.
  The [pinned table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L292-L749)
  names MX29L1100 for eight IDs and leaves twelve models unknown.
  Matsushita is a fallback for those twelve and ED-declared FlashRAM.
- The player service and libretro call `LaunchHardware::for_play` before
  opening progress. The `LaunchPlan` keeps the memory request, evidence
  (`ExpansionPakUse`) and effective hardware separate, and reports the
  television profile, save board and Joybus clock. Only the effective
  `LaunchHardware` goes to the session with that image. The core still
  derives and applies its own image settings. `AutoPak::for_cartridge`
  supplies verified per-port accessory recommendations separately, and
  `AutoPak::at_launch` adds what the save and header ID call for.

The [read-only inspector](REFERENCE_DIAGNOSTICS.md#cartridge-image-inspection)
shows the plan with player defaults. A known CIC does not guarantee a boot.
`Ipl3BootError` can still refuse a save size or mode, and a session reports
`CartridgeLoadError`. Neither a board hint nor an exact memory requirement
authorizes opening any save file.

### Direct cartridge execution test

The cartridge test loader starts the uncached kernel profile at an aligned
ROM word selected by the test. The physical bus serves aligned instruction
fetch and LW/LWU from the normalized image at `0x10000000`, through both
unmapped kernel aliases. Uncached byte and halfword loads use two
adjacent cartridge halfwords starting at the physical address with bit
0 cleared. The CPU selects the lane using the original address, so a
halfword read at word offset 2 takes bytes 4 and 5. The complete four
bus bytes must be present in the image for an idle read. See the
[PI external bus mapping](https://n64brew.dev/wiki/Memory_map?oldid=5763)
and [pinned ares bus comparator](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/bus.hpp).

Uncached ROM stores enter a one-word PI write latch and set IO_BUSY.
The CPU shifts the low word for SB or SH and sends the high word for SD.
The first store holds its value until the next covered ROM data read,
which returns the latch through the usual CPU lanes and clears IO_BUSY,
or until the nominal transfer expires. The reference uses the programmed
domain address, pulse and release clocks for two halfwords. The ROM bytes
remain immutable. Competing PI register writes while IO_BUSY set ERROR.
A backed ROM data load while a ROM write or ROM-to-RDRAM DMA owns PI sets
ERROR and takes the latched bus word. A DMA continues with its own
cursor. [Accu64 PBA1](https://github.com/rcombs/Accu64/blob/6de3fc7511084fd127b86cdab82bec756b157ea3/docs/qualification/timing-state.md#pba1-cartridge-reads-against-occupied-pi)
observed the posted word and the previously read header respectively
on two direct SummerCart64 orders. Narrow and merge loads use the
same PI word request by inference. The model groups posted writes to
unpopulated ROM space with read-only ROM writes because both drive the
same latch without a device effect. Later DMA buffers use the
existing latch model below. The DMA reset command clears ERROR without
consuming the ROM latch.
ROM fetches with a pending write, ROM doubleword reads and ROM stores
during DMA stop before effects. PBA1 also observed a posted word as
an opcode in an early busy window. The model lacks this fetch behavior
and the measured transition between latch and ROM replies.
The aperture and deadline model do not
qualify physical CPU stalls or combined bus arbitration. See
[pinned Nemu ROM write probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cart_memory/write.rs).

Idle ROM data reads and the first accepted ROM store advance
`PI_CART_ADDR` to the next halfword-aligned address after the PI bus
word. A narrow store uses the same PI halfword alignment as a narrow
load, while the CPU shifts the data into its original SysAD lane.
A latch-only read or ignored store leaves the cursor at the first store's
next address. The ROM test profile's instruction fetches and data reads
during DMA leave the DMA cursor alone. See
[N64brew PI_CART_ADDR rev. 5761](https://n64brew.dev/wiki/Parallel_Interface?oldid=5761#0x0460_0004_-_PI_CART_ADDR).

PI register offsets `0x34` and `0x38` read the same external data latch,
including through the usual PI mirrors and CPU word lanes. The latch starts
at zero and survives snapshots. The idle data accesses that advance
`PI_CART_ADDR` latch the bus word. Instruction fetches and ROM reads
during DMA leave it alone in this profile. Reading the register itself
does not complete a pending write. Each DMA buffer commit replaces both
halves with the last external halfword transferred, including any tail
discarded before RDRAM publication. The reference does not expose
intermediate strobes within a buffer.
[Libdragon's entropy sampler](https://github.com/DragonMinded/libdragon/blob/c1ef929df3b36ad598b41a5c66578404c63cb3a8/src/entropy.c#L55-L73)
uses the first offset. The values follow pinned ares
[register decoding](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/io.cpp#L73-L81),
[bus operations](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/bus.hpp#L27-L81)
and [DMA](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp#L1-L53).
These offsets lack a direct hardware capture here.

A cartridge console has no 64DD unless one is attached. Its register window
`0x05000000–0x05ffffff` and IPL window `0x06000000–0x07ffffff` expose
the PI open bus (see the 64DD paragraph below for a console with a
drive). The save window `0x08000000–0x0fffffff` also exposes
open bus when no parallel save device is attached. An idle CPU word
load receives the low halfword of the cartridge bus address twice.
Its PI_CART_ADDR advances by one bus word when the PI is idle. A pending
ROM store retains its cursor across a read of these open-bus windows.
Byte and halfword loads use the same PI halfword alignment and CPU lane
selection as ROM loads. EEPROM uses Joybus independently.

With no parallel board, an uncached store whose PI word fits wholly in
the save window starts a Domain 2 PIO write without a device recipient.
The usual SysAD lanes, first-write latch, busy flag and cursor apply.
A data read of a complete PI word in that window can consume this pending
write, as can the existing ROM and upper cartridge read paths. Once idle,
the window still answers with the address pattern. This follows the
[pinned ares PI latch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/bus.hpp#L27-L81)
for an absent device, with Pinch64's nominal domain timing. It allows
[libdragon's EverDrive probe](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/libcart/cart.c#L1069-L1076)
to run without emulating a flashcart. Stores during active DMA and
narrow stores straddling into ROM remain unsupported.

The same idle PIO read rule applies when both halfwords of a CPU data
access are beyond the mounted ROM image in Domain 1, outside an
attached IS-Viewer board's window. This models the image's decoded bytes and unpopulated
space. A ROM-to-RDRAM DMA starting beyond the complete mounted image
uses the same unpopulated Domain 1 span and the existing external
page latch. Its rounded halfword span must stay within one open
region. That region ends at the ROM aperture end, or at the window of
an attached IS-Viewer board. A transfer that starts in an even-sized
image and runs past its end into one such region applies the pinned
ares PI bus ([memory device](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/device.hpp),
[bus latch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/bus.hpp),
[page strobes](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp))
at the image's exact end: the ROM selected by the most recent strobe
(the transfer start or a page start) answers nothing past its last
byte, so the bus keeps the last halfword the ROM drove until the next
page strobe, which selects no device and latches its own address.
ares itself truncates a loaded ROM to a multiple of eight bytes, so for
other sizes its output differs; Pinch64 keeps the exact size. No
hardware capture covers this, so it is an extrapolation of ares's
model, not a measurement. An odd-sized image has no qualified end, and
such a transfer still stops.

The mounted image keeps its exact size, with one exception below.
Pinch64 neither mirrors it nor pads it, so no byte past the image is
ROM. Those addresses decode as unpopulated Domain 1 space, except where
an attached device such as the IS-Viewer board answers or stops. Retail
carts exist whose ROM is not a power of two in size, such as the 12 MiB
carts that the
[dumping guide](https://dumping.guide/carts/nintendo/n64) mentions, so
rounding an image up would invent data. A trimmed image is mounted as
given, since nothing records what its missing bytes held.

The exception is an image that ends inside the 1 MiB from `0x1000` that
IPL3 sums and compares with the header. There the header does record what
the missing bytes held. If the 6102/7101 checksum of the image followed by
zeros equals the header's, the ROM reads as zeros up to `0x101000`, so
the check passes. Those zeros are ROM to every guest access, including a
DMA toward the cartridge. Any other short image is mounted as given. That
includes one whose checksum follows the 6103, 6105 or 6106 rule, which
Pinch64 does not compute. The image's bytes, size and SHA-256 stay those
of the file, and code recording names only bytes that the file holds.

Past the image, pinned
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/cartridge.hpp#L7-L18)
selects its ROM only for page addresses below the loaded size; other
strobes latch the address. Pinned
[Project64](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/MemoryHandler/RomMemoryHandler.cpp#L20-L54)
likewise does not decode past the image: its PIO reads there return
the address open-bus pattern, though its
[DMA](https://github.com/project64/project64/blob/1e78614f1621b683e39633068897a8f65b6473d8/Source/Project64-core/N64System/MemoryHandler/PeripheralInterfaceHandler.cpp#L531-L535)
fills zero bytes. Pinned
[mupen64plus](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/cart/cart_rom.c#L57-L74)
and
[gopher64](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/device/cart/rom.rs#L14-L23)
return zero bytes there, which matches no documented bus behavior. No
public hardware probe shows a retail board mirroring its ROM past the
chip; the Retrode overdumps 12 MiB carts, but what they read past the
chip is not documented. If a probe shows mirroring, it belongs in a
per-board decode, not in image normalization.

The upper PI aperture `0x1fd00000–0x7fffffff` also uses the same
data-port open bus. XKPHYS or a TLB mapping can reach the part above
`0x1fffffff`.
An uncached word LL in this aperture uses the PI word read, then records
the translated physical address in LLAddr (`physical >> 4`) and sets LLBit.
See the [pinned XKPHYS limit probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/tlb64/mod.rs#L379-L437)
and [pinned ares LL](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L526-L534).
Physical addresses from `0x80000000` onward are outside the modeled PI bus.
A CPU store in the PI aperture drives the PI write latch and expires without
a device effect, or a covered PIO read consumes the latch first. This
lets guest software probe for absent flashcarts. A PI DMA wholly within the
unpopulated upper aperture uses the same resumable open-bus transfer as
other empty windows, with Domain 1 timing and page strobes. A halfword
transfer can end at `0x80000000`, the exclusive end of the qualified
window. Transfer validation includes the rounded halfword span. DMA
across the mounted image's end requires separate evidence.
See [N64brew Memory Map rev. 5763](https://n64brew.dev/wiki/Memory_map?oldid=5763)
and [libdragon flashcart detection](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/usb.c#L480-L547).

A launch may attach an IS-Viewer 64 development board before the first
retired instruction when the ROM ends at or before `0x13FF0000`. The board
answers the PI window `0x13FF0000–0x13FFFFFF` with 64 KiB of RAM, using
the same PIO write latch, deadline and cursor rules as a ROM store. Each
completed bus word stores two halfwords, wrapping within the window. A
halfword written at offset `0x16` is not stored; it sends that many bytes
from offset `0x20`, stopping at the window end, to a host output stream.
Snapshots copy the RAM. Restore leaves the text stream unchanged, drained
or not, so a replay emits its text again; restoring a snapshot taken without
the board detaches the board and its stream. The core keeps up to 1 MiB of
undrained text and counts later bytes as dropped.
DMA to or from the window stops before effects. The protocol follows the
[pinned nemu64-test writer](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/isviewer.rs)
and the [pinned ares board](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/isviewer.cpp).
The model leaves out the ares read-pointer reset at offset `0x04`, which
ares itself labels a compatibility workaround, and stops a count at the
window end where ares wraps. Neither choice has hardware evidence. Without the board the
window is unpopulated Domain 1 space, as on a retail cartridge. Loads and
PI_WR_LEN use the open-bus rules above, and stores only drive the PI
write latch. PI_RD_LEN into the window has no recipient, as for other
unpopulated ROM space.
Retail games probe the window for a development board and must see the
open bus rather than a stop.

`Machine::start_disk_drive_ipl3` boots a console with a 64DD attached, no
disk inserted and an empty cartridge slot, from a user-supplied 4 MiB IPL
ROM whose first word is `0x80270740`. IPL2 authenticates the IPL's IPL3
with the CIC-NUS-8303 or 8401 seed `0xdd` or the US development seed
`0xde` and the pinned ares checksums, sets PI Domain 1 timing from that
first word and hands off with `s3 = 1` (the 64DD), as the
[mupen64plus boot ROM HLE](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/bootrom_hle.c)
does. The drive decodes its C2 and sector buffers, ASIC registers and
microsequencer RAM at `0x05000000–0x050005bf` and the read-only IPL at
`0x06000000–0x063fffff`; the rest of both windows and the empty cartridge
slot stay open bus. Registers are the high halfword of each PI word, with
the names and bits of libultra's driver
([ultralib `piint.h`](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/include/PRinternal/piint.h)).
PI DMA moves buffers either way and the IPL toward RDRAM. A command sets
BUSY, completes after a delay and raises the mechanism interrupt, which
reaches the CPU as Cause bit 11 (libultra's `CAUSE_IP4`, in `OS_IM_CART`) until a BM_CTL write with
`CLR_MECHANIC_INTR`. Without a disk, commands that need one set the
mechanism error, and the results, delays, drive ID and HARD_RESET key
follow the pinned
[ares comparator](https://github.com/ares-emulator/ares/tree/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/dd);
the delays are its estimates, not measurements. The drive clock is BCD
year, month, day, hour, minute and second, counted in guest seconds from
2000-01-01 00:00:00 and kept across HARD_RESET and a host reset; each
clock command brings it up to date first, as mupen64plus's
`dd_controller.c` does. Snapshots name the IPL by SHA-256 and take
the image from the restoring machine. Byte and halfword stores to the drive's register window stop
before any effect, as libleo and the IPL store whole words; narrow loads
use the PI halfword lanes. The retail Japanese IPL reaches its no-disk logo and clock
screen in a private check; headless `cartridge run --disk-drive IPL`
boots this console.

`Machine::insert_disk` inserts a `DiskImage`, a validated NDD dump
(`0x3DEC800` bytes: the 4,316 logical blocks in order, 85 user sectors
each, no C2 parity). The drive then reports DISK_PRESENT and DISK_CHANGE,
as ares's `connect` does. A system area block (LBA 0, 1, 8 or 9 on a
retail disk, 2, 3, 10 or 11 on a development disk) must repeat a valid
record in all its sectors, and one of the disk ID blocks (LBAs 14 and 15)
must repeat its first sector. The record's defect lists must end in
order within its 192 entries. Its disk type and defect tables
place each LBA at a head, track and block, with the tables and steps of
[mupen64plus `disk.c`](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/dd/disk.c)
(`LBAToPhys`); positions with no LBA read zero. As ares's
[importer](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64dd.cpp)
marks them, a retail disk's LBA 12, a retail disk's invalid system blocks
and all of a development disk's retail system blocks and invalid
development ones read with C1 errors (BM_STATUS C1SINGLE and C1DOUBLE);
the retail IPL treats a readable LBA 12 as an unauthorized copy and does
not boot. A disk ID block that does not repeat also reads with C1 errors,
and an image with neither is refused: Pinch64 choices, as ares marks
table positions 14 and 15 (LBAs 15 and 14) and accepts the image.
With a disk, READ_SEEK and WRITE_SEEK (head bit 12, track at most `0x5D7`,
else an invalid-parameter mechanism error), RECALIBRATION and START move
the heads and set ASIC_CUR_TK with the lock bits `0x6000`. WRITE_SEEK
into the disk type's read-only zones sets the write-protect and mechanism
errors (ares `seekTrack`). A seek spins the motor up, active from its
completion; an active motor retracts its heads to standby after the
standby delay and stops after the sleep delay (3 and 1 seconds from
power-on; SET_STANDBY and SET_SLEEP take seconds in ASIC_DATA's low byte,
and bit 8 disables the delay, as in mupen64plus's `dd_controller.c`).
STANDBY and SLEEP move the motor directly. The buffer manager follows
ares's `bmRequest`. A BM_CTL write with START begins at the written
sector of the current track; each step raises the BM interrupt, which
shares Cause bit 11 with the mechanism interrupt and shows as
ASIC_STATUS bit 10. In read mode, steps for user sectors 0–84 copy
ASIC_HOST_SECBYTE + 1 bytes into the sector buffer and set DATA_REQ;
three C2 steps follow, and the last sets C2_XFER and either stops the
buffer manager or, with BLOCK, clears BLOCK and continues at the track's
other block. In write mode each step writes the sector buffer as the
sector the previous step requested and requests the next; the step
after the last sector acknowledges it. Writes go to a per-disk set of
written blocks, kept as guest state beside the read-only image, so
snapshots carry them; `carry_disk_drive_from` keeps them, with the
clock, across a host reset. Releasing a held BM_CTL RESET stops the
buffer manager and clears its requests and errors. Reading ASIC_STATUS
while the BM interrupt is raised lowers it and schedules the next step,
as ares's `io.cpp` does; a transfer step keeps the motor active, as
mupen64plus does. Seek, per-track, standby, buffer-manager start and
next-sector delays are ares's estimates, halved to Pinch64 ticks, not
measured hardware timing. Spin-up from standby or a stopped motor is
mupen64plus's estimate, a hundredth of ares's (about 11 ms): the F-Zero X
Expansion Kit sets zero-second standby and sleep delays, so its motor
stops after every track, and with ares's estimate its title screen
appears before the image has loaded from disk. ares never reaches that
case, as its SET_STANDBY and SET_SLEEP disable the delays. The SLEEP
and STANDBY commands keep ares's delays and condition (about 0.44 s and
0.34 s, charged only from a spinning motor); mupen64plus uses a
hundredth of each, charged only from standby or a stopped motor.
Snapshots name the disk by SHA-256 and need the restoring machine to
hold the same disk. `Machine::written_disk_image` returns the inserted
disk as an NDD dump with the written blocks in place, and how many
there are; the inserted image never changes. `Machine::eject_disk`
takes the disk out at any point, as ares's `dd.cpp` `disconnect` does:
the drive reports no disk, a command in progress completes with a
mechanic error, a running buffer manager stops with an error and the
motor stops. The disk-change flag stays as it was until a disk is
inserted, which sets it. `Machine::eject_disk` returns the ejected disk
as an NDD dump with its writes, and the drive forgets them.
`Machine::take_disk` takes it out the same way but returns the unchanged
image and its `DiskWrites`, which `insert_disk_with_writes` puts back under
the same identity; the headless runner and the libretro core keep disks
this way. A swapped disk stays across a console reset.
`DiskImage::from_dump` also reads a MAME dump (`0x435B0C0` bytes, every
physical track zone by zone, two blocks per track) and an SDK D64 image (a
0x200-byte header holding the system record and, at 0x100, the disk ID,
then the ROM area's blocks from LBA 24 and the header's RAM area blocks)
and converts each to the NDD dump of the same disk, following ares's
importer; snapshots, reports and `--disk-out` then use the NDD form. As in
ares, a D64 becomes a development disk: its header's first 0xC0 bytes,
with the format byte 0x10 and the disk type's 0x10 flag, repeat in the
development system blocks, and both disk ID blocks repeat its ID. Pinch64
also sets the record's reserved word at 0x18 to `0xFFFFFFFF`, as an NDD
system record holds it. The guest sees that word, where ares and
mupen64plus show the header's zero, but the NDD form must load again
after an eject or from `--disk-out`, and an NDD system record without it
is refused. ares's
rule that no LBA past the RAM area is stored also applies. A MAME dump
whose defect lists outgrow a zone's spare tracks is refused. A host-set clock is not modeled. With the retail Japanese
IPL and a retail disk-only title, a private check boots the disk to the
title's title screen; headless `cartridge run --disk-drive IPL --disk
IMAGE` inserts a disk.

`Machine::attach_disk_drive` attaches a 64DD to a cartridge console
before guest time starts, as when both are present at power-on. IPL2
still authenticates and boots the cartridge (`s3 = 0`), so the drive's
IPL is not authenticated; the drive's register and IPL windows decode
as above beside the cartridge, which finds the drive through them, and
`insert_disk` works as on a console with no cartridge.
`CartridgeSession::boot_image_with_disk_drive` boots this console; resets
keep the drive, its disk and written blocks, and the session's identity
stays the cartridge's, so a restore also needs the same drive, IPL and
disk (`Snapshot::matches_disk_drive`). In a private check the retail Japanese F-Zero X
cartridge with its Expansion Kit disk (disk type 3) loads from the disk
to the kit's title screen and attract demo; headless `cartridge run
IMAGE --disk-drive-ipl IPL --disk DISK` boots this console.

A launch may also attach a SummerCart64 board, with a raw SD card image or
an empty SD slot, before the first retired instruction. The model follows
the pinned firmware 2.20.2 sources: the
[register file](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_cfg.sv),
the [PI decoder](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_pi.sv#L266-L286)
and the controller's
[command](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/sw/controller/src/cfg.c)
and [SD](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/sw/controller/src/sd.c)
handlers. At launch the board is locked. Its windows read as unpopulated
Domain 1 space, and only the register file at `0x1FFF0000` sees stores,
where KEY halfwords `5F55 4E4C 4F43 4B5F` in sequence unlock it. A wrong
halfword restarts the sequence. Unlocked, `0x1FFC0000–0x1FFFFFFF` is
decoded: the register file answers halfword by halfword (SCR, DATA0/1,
IDENTIFIER `SCv2`, KEY, IRQ, AUX, zeros past them), and the 8 KiB data
buffer at `0x1FFE0000` answers PIO and PI DMA in both directions. Two
`FFFF` KEY halfwords lock it again. Stores use the ROM store's PIO latch
and deadline, and each completed bus word is two halfword writes. DATA
writes are the command arguments; reads return the last results. The
command halfword runs the command; DATA writes later in the same bus word
are ignored, as by a busy board.

The firmware's microcontroller finishes a command after a delay that
depends on the command and the card. The model finishes it at the command
halfword, so `CMD_BUSY` never reads as set; this is a comparator choice,
not a timing claim. Modeled commands are IDENTIFIER_GET, VERSION_GET
(2.20.2), CONFIG_GET for options 0–3 and 6, CONFIG_SET of ROM write enable,
SD_CARD_OP init, deinit, status and byte swap, SD_SECTOR_SET, SD_READ and
SD_WRITE to the data buffer, USB_WRITE_STATUS, USB_READ_STATUS and
USB_WRITE. Results and error codes follow `cfg.c` and
`sd.c` in their check order, including the SD lock that init takes and
deinit releases, and the sector advance after each transfer. A transfer's
success reply returns the address that `cfg_translate_address` rewrote:
the buffer's internal address, `0x05000000` plus the offset. SAVE_TYPE
reports the cartridge's save board. CONFIG_GET returns ROM write enable as
the unshifted SCR bit (4). An initialized card reports a high-capacity card
in 50 MHz mode.

The USB port has a virtual host attached. It takes each packet as soon as
the firmware sends it and never sends data, so USB_WRITE_STATUS reports
idle and USB_READ_STATUS reports no data. This too is a comparator choice:
the firmware streams through the board's USB chip and an attached host
drains it. USB_WRITE translates its address like `cfg_translate_address`
with SDRAM and the data buffer, returns the rewritten address, and sends
the packet's datatype (the length argument's top byte) and bytes to the
host. With ROM write enabled, PI DMA from RDRAM may write SDRAM past the
cartridge image, below an attached IS-Viewer's window. The board keeps
those bytes, marked one by one, so USB_WRITE can send them; libdragon's
UNFLoader driver writes its debug area at `0x13800000` this way. A packet
must lie in the data buffer or in bytes the guest wrote. Sent packets are
host output, bounded at 1 MiB undrained (each packet also counts 64 bytes)
with every later packet counted as dropped until the next drain, like
IS-Viewer text: snapshots, restores and the state digest
leave them out.

The model refuses, before any effect, a command or window it does not
represent: other configuration options, GET_INFO, time, settings,
USB_READ (which waits for host data that never comes), AUX,
64DD, writeback, flash and diagnostics commands, a command-finished
interrupt request, SD transfers that would reach SDRAM, flash or the
board's EEPROM buffer, a transfer whose length passes the firmware's
32-bit range check only by wrapping, sectors past the card's end, the ROM
shadow and save buffers in the unlocked windows, DMA that leaves the data
buffer, open-bus DMA that would reach a window the board decodes, and ROM
stores while ROM write is enabled, PI DMA that would write SDRAM over
the cartridge image or with ROM write disabled, a USB packet from an odd
address (odd lengths are accepted: libdragon sends them, and the firmware
passes the length to the USB DMA unchanged) or from SDRAM the guest did
not write, and any CPU load or PI DMA
that would read SDRAM the guest wrote. Unknown command IDs and the invalid
arguments of the modeled commands return the firmware's error codes
instead; CONFIG_SET of another option is refused. ROM beyond the mounted
image keeps the retail open-bus model rather than the board's SDRAM, a
qualified choice, except that reads of bytes the guest wrote stop. The
board starts with zero results and buffer, an uninitialized card and a free
SD lock; leftovers from the board's bootloader or menu are not modeled.

libdragon's UNFLoader USB log runs, as the
[USB log fixture](../crates/pinch64-headless/tests/fixtures/libdragon-sc64-usb/README.md)
checks. `debug_init(DEBUG_FEATURE_ALL)` with a FAT16 card image was also
seen to send its heartbeat and `debugf` text and to write a file through
the mounted SD filesystem, in a manual run for
[#1691](https://github.com/boburning/pinch64/pull/1691) that no test repeats.
libcart's `sc_init` turns ROM write on and leaves it on, so a later ROM
store, such as libdragon's IS-Viewer probe at `0x13FF0000` without an
attached IS-Viewer board, stops.

The card image is read-only media. The machine keeps each sector the guest
writes that differs from the image, and snapshots carry those sectors and
name the image by its SHA-256; decoding a snapshot requires the same
image, and an in-memory snapshot carries the image like the cartridge. A host
exports the image with the written sectors applied as a new file, or keeps
the written sectors in an `SdCardWrites` file (the image's SHA-256 and each
sector by number) and puts them back before the console runs, which keeps
the card's identity, so states from the earlier session still match. The host cartridge session attaches the board at launch and keeps it, and
the card's written sectors, across a reset. A reset is a power cycle, so
the board starts locked with its card uninitialized and no SDRAM written,
while the card keeps its contents. USB packets nobody drained stay
host output across the reset. A restored state needs the same board and card image and
brings back the card contents it was taken with. Headless
`cartridge boot` and `cartridge run` attach it. The libretro core attaches
it for its SummerCart64 subsystem, with the card and its writes file in the
save directory, and for its debug boards option, which logs the board's
USB text; the desktop players do not yet.

PI_WR_LEN can read one unpopulated window into RDRAM. The initial
physical address supplies the low halfword for the open bus. The PI
latches a new address at each page boundary in the selected domain,
including when
the address advances through part of a buffer discarded by the RDRAM
alignment rules. The latch survives buffer commits and snapshot restore.
These reads use the same nominal write buffers, deadlines and interrupt
as ROM-to-RDRAM DMA. See the
[PI open-bus rule](https://n64brew.dev/wiki/Parallel_Interface?oldid=5761#Open_bus_behavior)
and [pinned ares DMA comparator](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp).
PI_RD_LEN can likewise transfer from aligned RDRAM to an unpopulated 64DD,
save or upper PI window, or, without a SummerCart64, to Domain 1 space past
the mounted image. The transfer advances its nominal PI cursors and
raises the completion IRQ. The external writes have no recipient.
Physical PI timing remains outside this profile.

#### RDRAM and RI

The cartridge direct test profile supplies the base console's zeroed
4 MiB of RDRAM at physical zero. Both unmapped kernel aliases use that
storage. Cold cartridge execution starts with two unselected 2 MiB
chips, or four and 8 MiB of RDRAM with the Expansion Pak described
below. Once the RI bus is active, each enabled chip responds to the
2 MiB address span selected by DeviceId. Reprogramming an ID changes
which address selects the chip while retaining its contents. The
first enabled matching chip supplies the reference selection, as in
[pinned ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.cpp).
Electrical contention between duplicate IDs remains unqualified.
CPU accesses, cache fills and writebacks, and SP, PI, AI and SI transfers
use this same map. Cache tags retain the original physical address.
Cache hits continue to use the stored line after a chip moves, including
for linked and reverse-endian data accesses. SI moves a frame in
eight-byte RDRAM beats, including across independently selected chips.
Device cursors remain physical and each memory transfer resolves the
current selection. A previously issued transfer to an unselected span
uses zero data for a memory read or discards the memory write. While
the bus is active, an uncached CPU load or store in RDRAM memory space
below `0x03F00000` that no selected chip answers also reads zero or
discards the store, per [RI revision 5302](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302).
The retail IPL3 relies on this when it test-writes the next 2 MiB module
slot to find the end of installed memory. The RI reports such an access
as a missing acknowledgement in bit 0 of RI_CURRENT_LOAD. A data
cache fill of a line that no chip answers fills with zeros, and a dirty
line's writeback to such space is discarded. Both also count as
unanswered accesses, including a writeback after the line's chip moved
to another ID. Cached accesses, including LL/SC and reverse-endian ones,
use these lines like any other, and MI Upper does not gate them, as for
answered RAM. Create Dirty Exclusive for such a line, instruction cache
fills, instruction fetch, uncached reverse-endian accesses, uncached
accesses during MI Upper, and cached fills, writebacks and uncached
accesses during MI Repeat stay uncovered
and stop with an unsupported exit.
The reference always reads zero; the page's unverified report of stray
nonzero reads in some regions is not modeled. The reference requires a selected range for a new AI or SI
transfer. A new PI transfer may also cover addresses that no chip answers while
the bus is active: each buffer there discards its write or reads zero, and the
transfer keeps its length, timing and completion, as in the
[pinned ares RDRAM](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.hpp).
Homebrew relies on this when it loads a fixed length past the end of memory.
No hardware capture covers it. Such a transfer does not set the
missing-acknowledgement bit; ares sets it unless all its chips are enabled, in
order and at stable current.
A span with unanswered bytes that reaches the end of the 24-bit PI_DRAM_ADDR
stays refused. Raw chip bytes and RI registers survive
restore. The digital map follows [RDRAM revision 5944](https://n64brew.dev/wiki/RDRAM?oldid=5944#0x01_-_DeviceId).
The cold chip Mode register retains the programmed current bits and
the automatic selector. The reference uses the inverted six-bit CCI
and complementary Mode readback. Automatic readback uses the programmed
effective value, matching the pinned comparator's internal-current
approximation. An RDRAM read at CCI 8 or below supplies zero, CCI 14 or
above supplies stored data, and the range between them has linear
per-set-bit retention. The fixed thresholds are the low endpoints of
the pinned ares per-chip ranges. Sampling uses a deterministic SHA-256
function of guest retirement and chip backing address. Ordinary stores,
raw chip observation and previously filled cache lines retain their
data. New CPU cache fills, uncached accesses and RCP DMA reads use the
same response. See [N64brew current calibration](https://n64brew.dev/wiki/RDRAM?oldid=5944#Current_Control_calibration)
and [libdragon's measured-read bootstrap](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/rdram.c#L186-L326).
Automatic-current slope, stabilization timing and electrical response
remain outside this reference model.
The base profile stops outside the installed window. It has its own
cartridge devices, and the M1 loader explicitly attaches its diagnostic
devices to the same RAM capacity. This test setup assumes RDRAM is
available and leaves initialization to later slices.

A cold cartridge launch may install the Expansion Pak before the first
retired instruction. The RI chain then has four 2 MiB devices instead of
two, all with the same device type, manufacturer and reset state, and RAM
grows to 8 MiB. Guest boot code discovers, numbers and enables the extra
devices through the same broadcast and per-device registers; the core does
not pre-map them. This follows the [pinned ares four-device chain](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.cpp).
The production libdragon IPL3 reports 8 MiB at DMEM 0 on this chain.
Hosts choose it per session (`LaunchHardware` in `pinch64-host`), and a
renderer must use the matching 8 MiB RDRAM size.
See [RDRAM revision 5944](https://n64brew.dev/wiki/RDRAM?oldid=5944).

For the player and libretro in Auto mode, the shared host reads the normalized homebrew declaration
([`ED` at 0x3C–0x3D](https://n64brew.dev/wiki/ROM_Header?oldid=5943#Homebrew_ROM_Header_special_flags),
[libdragon producer](https://github.com/DragonMinded/libdragon/pull/1005)).
Bits 3:2 at 0x3F encode unspecified, unused, recommended or required in
ascending order. Only a declared unused Pak keeps 4 MiB. Every other
declaration and every image without the marker gets 8 MiB, because the Pak is
backward compatible and many images, ROM hacks included, need it without
declaring it. [ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/desktop-ui/settings/settings.hpp#L117)
and [Mupen64Plus](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/main.c#L427)
also install it by default. Mupen64Plus's
[ROM database](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/data/mupen64plus.ini#L6711-L6746)
disables it for one title family, Iggy's Reckin' Balls. Pinch64 has no
per-title 4 MiB exception yet, so Standard memory is the manual choice
there. The `ED` declaration describes the supplied bytes and confers no
known-revision identity or save assignment. A manual choice wins. Libretro
logs the selection, its source (declaration or exact revision) and effective
memory when possible and warns on a disabled required Pak, declared or
recorded. Reset keeps the resolved hardware. The player resolves the raw or
ZIP image before opening progress and reports a conflict during play and
pause. Diagnostic CLI launches retain their existing explicit policies.

The cartridge profile exposes the digital RDRAM interface controls at
physical `0x04700000` through `0x047FFFFF` in 32-byte mirrors. Aligned
word loads and stores expose RI_MODE bits 3:0, RI_CONFIG bits 6:0 and
RI_SELECT bits 7:0. RI_MODE starts with both STOP gates set. RI_CONFIG
and RI_SELECT start at zero. The zero selector follows the libdragon
cold-start gate and the ares power-on state. The model latches the
programmed fields and observes the same values through all mirrors.
RI_REFRESH at offset `0x10` starts at zero and retains bits 22:0, including
the clean and dirty delay bytes, bank, enable, optimize and four-chip
multibank mask. Libdragon programs and reads it after chip discovery.
With automatic refresh enabled (bit 17), toggle BANK (bit 16) at
each VI horizontal boundary, including when output is off. At that
boundary copy the bank into REF_ROW bit 19 of enabled chips on the
active bus. Preserve the programmed row bits. Clearing EN holds both
bank fields. A CPU read on the boundary precedes the update, and a
store there supplies the new controls. The same line clock and register
state continue across stops and restore.

[RI revision 5302](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302#0x0470_0010_-_RI_REFRESH)
identifies HSYNC as the trigger and [NEC page 9](https://datasheet.datasheetarchive.com/originals/library/Datasheet-048/DSA0080865.pdf#page=9)
locates the device bank field. In [Accu64 #1230 and #1231](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/timing-state.md#L429-L495)
the stopped-output polling rate depended on H_SYNC. With an active
beam and closed windows the first chip's bank agreed with every stable
pair of bracketing RI reads, with either OPT value. Both fields held
when disabled and progressed again on resume. One update per horizontal
boundary, its exact phase and the extension across chips, bank masks and
regions are nominal. Hardware [polling gaps](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/timing-state.md#L501-L527)
depend on the observer. Refresh delays, row-number progression and
physical retention remain unmodeled.

A word store to RI_CURRENT_LOAD applies the manual six-bit CONFIG
input or selects the automatic source, regardless of the store data.
The applied source is separate from later writes to CONFIG. The
reference records the digital selector. Reading RI_CURRENT_LOAD returns
ones in bits 1 and 2, STOP_R in bit 3, and TSEL[0] in bit 4. The missing
acknowledgement bit starts clear. An unanswered CPU transfer as described
above sets it. Reads preserve it. Any write reaching RI_ERROR (0x04700018)
clears it. This uses the existing snapshot flag and [RCP word lanes](#direct-cartridge-execution-test). RI_ERROR reads still
stop because UnexpectedNAck and OverRangeError are untracked. This does
not add error detection for DMA or change the existing assumptions about
constant bits in CURRENT_LOAD, marked for verification by N64brew. RI clock
errors and analog timing remain outside this slice. See
[RDRAM Interface revision 5302](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302),
[Memory Map revision 5763](https://n64brew.dev/wiki/Memory_map?oldid=5763),
the [libdragon cold path](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/ipl3.c),
and [ares RI power-on](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/ri/ri.cpp).

The first uncached RDRAM Delay broadcast uses the register window at
`0x03F80000–0x03FFFFFF`. It requires the applied current source, the
qualified RX/TX selection and standard mode. Register offset 0x08
mirrors every 0x40 bytes below the separate Row region. In the reset
write phase, the chips sample across the words of a repeat burst.
A sufficiently long repeat maps the CPU word 0x18082838 to the
sampled value 0x28381808. The reference retains the shared writable
Delay fields and consumes Repeat only on success. With WriteDelay
set to one, a later broadcast samples the original guest word.
Resetting the devices again after the broadcast remains outside the
covered sequence. See
[RDRAM Delay rev. 5944](https://n64brew.dev/wiki/RDRAM?oldid=5944#Reset_Complications),
[RI register addressing rev. 5302](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302#Memory_addressing)
and the [pinned ares register handling](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.cpp).

After the Delay broadcast, aligned uncached CPU words can configure the
installed 2 MiB chips: two in the base profile, four with the Expansion Pak.
The broadcast register aperture writes DeviceId, digital Mode fields, RefRow
and RasInterval to every installed chip. A directed
register access selects a matching enabled chip or the first disabled
chip in the SIN/SOUT chain. The 2 MiB geometry ignores the low bit of
the selected ID. Directed reads expose a responding enabled chip. Mode
readback follows ares for current-control field inversion, including CE.
SkipValue reads zero as documented. Writes to a missing chip have
no effect and an absent or disabled chip supplies zeros on these reads.
The first unicast write can remap the first disabled chip, and enabling
that chip exposes the next disabled chip to directed programming.

An enabled chip exposes the modeled NEC 2 MiB DeviceType as
`0xb4190010` and DeviceManufacturer as `0x00000500` in bus byte order.
Both words are read-only. Software can program RasInterval per chip or
through the broadcast window. Each of its four fields retains five bits
in the documented order. DeviceType and RasInterval occupy even words.
DeviceId, Mode, RefRow and DeviceManufacturer occupy odd words. A
directed read of Delay returns the shared broadcast value with the low
bits of its AckWinDelay, ReadDelay, AckDelay and WriteDelay fields fixed
at 3, 3, 2 and 3, as in pinned ares: 0x2b3b1a0b after the IPL3
broadcast, which the pinned Nemu probe records on hardware. RefInterval,
MinInterval, AddressSelect and the six reserved words read zero. The
model accepts no store that changes them or a directed Delay, so they keep
the reset value. Those stores stop as unsupported, except a store that MI
Repeat spends on the reserved words.

Without MI Upper or Repeat, CPU loads of any width see the same bus
words: LB, LH and LWL take lanes of the addressed word, and LD reads
the even word followed by its odd word, which reads zero without
Upper. With Upper, an uncached word load reads the addressed register,
so odd words also become visible; MinInterval and the odd reserved words
read zero. No probe covers even words under Upper, so their value
follows ares, which does not model Upper. A cached load fills its
data-cache line from four such words. The probes observe only the first
doubleword of a cached line; filling the rest as four directed word
reads is a model choice. Uncached narrow and doubleword loads with
Upper, and a cached miss in the aperture with Upper, stop as
unsupported; a resident line still hits. Any cached store to the aperture
stops by address, whatever Upper or the RI bus state decodes, so a
register line is never dirtied or written back. See the
[pinned Nemu register readback](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rdram/rdram_regs.rs),
[pinned ares register reads](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.cpp)
and [RDRAM RasInterval fields](https://n64brew.dev/wiki/RDRAM?oldid=5944#0x06_-_RasInterval).

The directed Row register at offset `0x200` is separate from the
DeviceType mirrors. With the chip bus active and MI Upper and Repeat
clear, an uncached CPU word read returns zero. This uses the initial
Row value from the [ares chip model](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/io.cpp#L1-L16).
The [NEC register table](https://datasheet.datasheetarchive.com/originals/library/Datasheet-048/DSA0080865.pdf#page=9)
assigns index 128 to the currently sensed rows. The reference does not
track physical row activation or provide hardware entropy. Row stores,
other offsets in Row space, narrow loads and cache fills there remain
unsupported. Libdragon samples both `0xA3F00200` and `0xA3F00600`
alongside the PI data latch.

MI_MODE command bits 12
and 13 clear and set Upper, with set taking precedence. MI_MODE read
bit 9 reports the flag. Without Upper an odd chip word read supplies
zero. The odd-word stores reach the selected chip without setting Upper,
as used in pinned libdragon and implemented in pinned ares. The RDRAM
hardware description warns about odd-word lane loss and about readback
before calibration. The boot program reads Mode before calibration and
reads the description after calibration. The digital reference uses the
comparator's description and RAS register readback once the chip is enabled. Uncached ordinary RAM accesses with Upper, other
device register operations, MI Repeat into chip registers that hold state,
per-chip current programming, live addressing changes for RDRAM data,
physical RAS/refresh timing and analog calibration remain outside the
covered slice. The
[pinned libdragon sequence](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/rdram.c#L328-L388),
[chip registers and chain selection](https://n64brew.dev/wiki/RDRAM?oldid=5944),
[RI address mapping](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302),
and the [pinned ares comparator](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdram/rdram.cpp#L52-L180)
give the selected digital behavior.

#### RSP and SP

See also [CPU accesses to SP memory](#cpu-accesses-to-sp-memory),
[RSP issue and pipeline waits](#rsp-issue-and-pipeline-waits),
[SP DMA timing](#sp-dma-timing) and [RSP instructions](#semaphore-and-rsp-instructions).

The cartridge profile includes separate 4 KiB SP DMEM and IMEM banks.
Uncached aligned CPU word fetches, loads and stores use the same local bytes
through all mirrors in the physical range `0x04000000–0x0403ffff`.
Bit 12 selects the bank and bits 13–17 select the mirror. Uncached CPU
byte and halfword reads extract the big-endian lanes of an aligned
word. Byte and halfword stores replace that word with the low 32 register
bits shifted into the addressed lane. A doubleword store writes its
high word and leaves the following word intact. These rules follow the
[pinned SP memory probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/sp_memory/mod.rs)
and [N64brew bus rules](https://n64brew.dev/wiki/Memory_Map?oldid=5763#Physical_Memory_Map_accesses).
CPU local memory loads, stores and uncached instruction fetches do
not wait for HALT. A CPU access at a
retirement completes before that tick's RSP issue, and an IMEM write is
visible to the next fetch. The X105 IPL3 needs this: it keeps its stack
at the top of IMEM and stores to it while its RSP stage runs, as in the
[N-IPL decomp](https://github.com/decompals/N64-IPL/blob/928f59089c18a95cbffa59938a18fa6032c5d78c/src/ipl3.s).
The pinned [ares bus](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/bus.hpp)
also serves CPU local memory without checking HALT. Cached accesses,
doubleword reads (including LDL/LDR), any RSP fetch buffering of IMEM
and same-cycle bank arbitration remain outside the covered behavior.

The CPU accesses implemented SP DMA, status and semaphore registers
through 32-byte mirrors in `0x04040000–0x0407ffff`. SP_PC has its own
32-byte mirrors in `0x04080000–0x040bffff`. Uncached byte and halfword
reads extract lanes from one aligned register read, so a semaphore read
acquires it even if the chosen lane does not contain the bit. Uncached
byte and halfword stores deliver the shifted full low word. An aligned
doubleword store delivers its high word to a single implemented register.
IMEM BIST and doubleword reads remain uncovered. See [Memory Map rev. 5763](https://n64brew.dev/wiki/Memory_Map?oldid=5763)
and the pinned ares [apertures](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/bus.hpp)
and [register selectors](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/io.cpp).

The RSP starts halted. While halted, SP_PC reads return the resume PC
and writes replace it. While running, CPU reads still complete.
[N64brew](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376#SP_PC)
reports unreliable data in this case. Pinch64 uses the current modeled
instruction offset as a deterministic sample, including the slot address
during a pending branch. This choice does not establish a hardware value
or pipeline phase. [ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/io.cpp#L167-L185)
randomizes the running value. Active SP_PC writes remain unsupported.

A halted SP_PC write replaces the next instruction address. A pending
taken branch still redirects after that instruction. An untaken branch's
old fallthrough is discarded. In the [v78 console log](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v78_ntsc_001.txt#L27),
all 64 stops at the branch took the clean restart path, while all 32 stops
at its slot reached the alternate marker after IMEM replacement and a
restart at zero. The [probe](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/rdp_timing/task_timing_v78/main.c#L719-L745)
does not independently show the first replacement instruction's effect
or the exact landing address. Keeping the redirect follows the
[experimenter's interpretation](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/REPORT_en.md#L4260-L4268).
The untaken case is a model control.

SP_STATUS covers set/clear HALT, clear BROKE, and the eight signal flags.
The RSP reads the same status through MFC0 and can
issue the same covered commands through MTC0. SP_STATUS writes ignore
bits 31:25 on both paths. Bit 24 remains the set command for signal 7.
A paired set and clear leaves the corresponding flag or interrupt unchanged.
CPU code can upload words to IMEM, select a start PC and release HALT. The direct test driver advances the RSP with its own retirement
budget. This does not advance the VR4300 retirement position or define
interprocessor clock scheduling. An RSP instruction that sets HALT
retires, commits its sequential or branch-slot continuation, and exits
as Halted. A CPU release then resumes at the recorded PC. BREAK latches
HALT and BROKE and returns the existing Break result. This follows the
[pinned ares MTC0 dispatch](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/interpreter-scc.cpp)
and [instruction epilogue](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/rsp.cpp),
with independent execution through the pinned [paraLLEl-RSP status handling](https://github.com/libretro/parallel-rsp/blob/9ab776a2ce28899769c4f911403234cac62fc799/rsp/cp0.cpp#L75-L105).
Instructions
fetch from IMEM using the 12-bit PC and read or write DMEM using its byte
lanes, including misaligned and wrapping scalar halfwords and words. The
byte and halfword loads select signed or unsigned register extension, and
the corresponding stores update only their selected lanes. LW and LWU
both transfer the full word into the 32-bit register, including wrapped
DMEM reads as in the [pinned LWU probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_lwu.rs).
Unsupported or uncovered instructions stop before effects. RSP COP0
registers 8–15 reach DPC_START, DPC_END, DPC_CURRENT, DPC_STATUS and the
four counters in CPU order, as in [RDP interface rev. 5765](https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765).
MFC0 and MTC0 follow the CPU path's rules, so a DPC access the CPU would
refuse stops the RSP before effects. Single-stepped access stays outside the
profile. XBUS transfers read the RSP's own DMEM.

Cold cartridge execution advances the RSP on the second and third guest
ticks of each group of three. The ratio follows the [VR4300's 93.75 MHz
PClock](https://n64brew.dev/wiki/VR4300?oldid=5928) and [RSP's 62.5 MHz
clock](https://n64brew.dev/wiki/Reality_Signal_Processor?oldid=4813). A guest
tick is one nominal PClock. A CPU retirement takes one tick, the CPU stalls
below add ticks in which nothing retires, and at most one RSP issue,
a single instruction or a scalar/vector pair, falls on each tick. CPU
accesses and the existing device advances, including SP DMA, precede the
RSP tick. HALT suppresses issue without changing
the phase. BREAK or self-halt settles RSP state before the next CPU boundary.
If the RSP instruction is unsupported, the CPU retirement remains committed.
The run reports the IMEM PC and word and preserves the pending tick for
retry before another CPU instruction or interrupt. Request stops are checked
before retry. The direct cartridge test driver continues to use an independent
budget.

#### Cartridge CPU timing

An untaken branch-likely on cold cartridge redirects to PC + 8 and owes
one tick for the annulled slot. The slot has no fetch, effects or retirement.
A stop at fallthrough can observe the tick still pending. The
[pinned branch-likely probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L12593-L12662)
expects four clocks for three retired instructions including BEQL, BNEL,
BGTZL or BLEZL. The shared branch path applies that cost to other likely
forms too. The probe measures elapsed clocks only. The exact interrupt
edge and speculative fetch behavior remain unqualified. Direct diagnostics
keep their retirement clock.

##### COP0 and load interlocks

On a cold cartridge, an accepted MTC0 or DMTC0 to a register other
than Count takes two PClocks. The register and latch effects occur at
retirement. One stall tick follows, even for a write to read-only Random.
The [pinned instruction timings](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L735-L867)
give two clocks for writes to Random, EntryLo0/1, register 7 and EntryHi,
and one for standalone reads. The short [Compare signalling cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/compare.rs#L76-L188)
also agree with this write cost. Applying it to the remaining destinations
is an inference. Count retains the divider restart and four-read sequence
above. Adding a stall to that model advances the third read too soon.
The timing probes do not establish the exact register visibility edge
or pipeline overlap.

On the same cartridge clock, MFC0 and DMFC0 owe one extra PClock when
the next resident kernel instruction is an integer arithmetic, logic or
shift operation with the nonzero destination in its encoded rs or rt.
The [Wired dependency pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8956-L8980)
expect three clocks for a read followed by a dependent ADDIU and two for
an independent pair. The [Compare polling loop](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/compare.rs#L112-L155)
counts six clocks for five instructions including MFC0 Cause followed
by SRL. Extending this to the other integer operations, including an
immediate destination in rt, is an inference from the [integer load
pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8996-L9043).

The read retires with its value and a pending stall. In a delay slot the
comparison uses the branch's resume PC. Interlock inspection requires a
live I-cache hit through the cached kernel translation. This covers KSEG0
and valid cached 32-bit kernel TLB mappings. The Count refill below can
make a successor resident before this inspection.
Direct diagnostics keep their retirement clock.

**Instruction refills before MFC0 Count.** The cached successor can delay
the sample itself. In [Accu64 UCP1](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory-map.md#L630-L659)
invalidating only the next line adds 21–27 Count to entry. The immediate
and later copies stay within one Count. [CTR1](https://github.com/rcombs/Accu64/blob/251c9d0ddf0528dcdeddd867e2eda8e861765c07/docs/qualification/cpu.md#L2479-L2514)
also places the refill in both copies for a Count read in a jump slot,
including jumps into the middle of a line and a hot store as the first
consumer. The closing interval is unchanged. Keep the 44-clock instruction
fill from Accu64 ID 39. This models the placement but falls 3–4 Count
short of CTR1's 25–26 Count contrast.

On the cartridge clock, service a cached KSEG0 MFC0 Count's own miss
first. This part is inferred from [NEC U10504EJ7V0UMJ1](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf)
§§4.6.3, 4.6.9 and 6.3.3. A miss stalls RF before the CP0 read in DC,
while Count keeps advancing. For a resident read, also service a miss on
the sequential successor or the delay slot's resume PC if it is aligned,
in cached KSEG0 RAM and at a different cache index. Use the ordinary
publication check and line fill. Do not speculate through the TLB,
evict the read itself or retry an invalidated prefetched word.

For each such refill, keep the filled line and the remaining stall ticks.
Retry at the same PC with the slot, Random and destination intact.
Check interrupts again before issue. The precise interrupt edge and
saved EPC are model choices pending console evidence. Other fetch
paths and DMFC0 retain their existing timing.

For MFC0 Count, the immediate integer consumer sees the issue sample.
If the divider advances at the next tick and the consumer leaves the
read's destination intact, the register then holds the later sample.
In [Accu64 #1361](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L444-L460),
[sixteen immediate SUBU consumers](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/dcache_index_spacing_program.S#L377-L407)
took 83 clocks against 67 with intervening instructions. On opening
half one the final subtraction saw +39 Count and the retained register
gave +40. The OR and SUBU pair in the cache controls below also exposes
the two samples. Applying this distinction to other interlocked integer
operations is inferred. DMFC0 still supplies one value.

An immediate SW of the MFC0 Count result to a resident data line also
owes one extra clock. In the [CTR1 sequential body](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/fixture_count_target_refill.S#L136-L162)
the [hot SW](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/count_target_refill.c#L172-L179)
and register copy have the same [warm checks](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/count_target_refill.c#L245-L260)
on [both Count halves](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/docs/qualification/cpu.md#L2560-L2580).
Relative to the last pre-stamp the store sees +1 Count. The later copy
sees +1 or +2, one below the closing stamp at +2 or +3. With a fixed
issue cost these two closing deltas put the stamps five clocks apart.
Model the wait before SW and retain the later value after it. Require
an independent base and an aligned, unwatched cached hit outside MI
Repeat. The store uses the earlier sample even if the next transfer
uses the later value as its base for the data port check. A miss, an
uncached target or a different transfer keeps its previous timing.

Model the retained change at retirement of the immediate consumer.
The pending register survives stops, stalls and snapshots. It prevents
[a run of resident instructions](#resident-instruction-runs) until
ordinary execution handles the consumer. A pipeline flush before that
retirement discards the change. Intermediate visibility and interrupt
choices remain unqualified.

Cached integer loads use the same one-clock delay before an immediate
integer ALU consumer. [NEC §4.6.5](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf#page=110)
places this delay one clock beyond a D-cache miss. The pinned
[producer and control pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8785-L8942)
cover signed and unsigned loads, left/right merges, LL and LLD.
The [immediate](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8996-L9187)
and [arithmetic, logical and shift pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L9728-L10249)
exercise the encoded fields. A match on both fields costs one tick in
total. A load to GPR zero or a match only on rd costs none. This model
is limited to supported encodings. Uncached data needs separate timing
evidence, available below for SP local memory, selected register ports
and RDRAM words.

In COP0-enabled CPU profiles, LUI accepts an extra rs. MFHI and MFLO
accept extra rs and rt fields, and MTHI and MTLO accept extra rt and rd
fields. The pinned
[LUI](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L9170-L9187)
and [HI/LO pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L9488-L9583)
exercise the same rs/rt interlock after a cached load, including an
extra field. They check timing only. No additional COP0 read delays
are inferred for these forms.

For results, follow the ordinary operand selection in
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter.cpp#L112-L117).
Only rd selects the destination of MFHI/MFLO. Only rs supplies the value
of MTHI/MTLO. LUI sign-extends the shifted immediate as in
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L547-L549)
and [Gopher64](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/src/device/cpu_instructions.rs#L175-L177).
This extends the canonical operation in NEC U10504EJ7V0UM00, LUI, p. 457.
[CEN64](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/functions.c#L155-L173)
instead adds the rs value. A console readback with a nonzero source
value is still needed to distinguish these models.

The same CPU profiles accept fixed shifts with an extra rs, SYNC with
extra fields, and BLEZ, BGTZ and their likely forms with an extra rt. Pinned
[shifts and SYNC](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L10088-L10268)
and [branches](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L11058-L11236)
support comparing both fields after a cached load. Existing COP0 read
timing remains restricted to the previously supported forms.

The extra fields affect that comparison only. As in
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter.cpp#L30-L160),
fixed shifts use the encoded amount, SYNC has no register effect and
signed zero branches test rs alone with normal delay slot rules.
These are inferred results. The probes use zero shift destinations,
time SYNC without reading a result, and use branch offset one with a
NOP slot. [CEN64](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/opcodes_priv.h#L111-L126)
routes SLL and SYNC through a [shared shift handler](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/functions.c#L1374-L1387)
that can use rs in the shift amount or write rd. Physical results for
these extra fields remain unverified.

For cached integer loads the immediate consumer can also be a
[move or HI/LO instruction](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L9188-L9726),
[trap or memory operation](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L10269-L10798),
or [branch or register jump](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L10818-L11311).
Compare both fields for integer operations and COP0 moves, including the
operation selector in REGIMM or COP0 and the destination of another
integer load. COP1 compares only its GPR field (rt for a transfer, rs for
a memory address). A direct jump target does not denote a GPR. The
extension from JR to JALR, from immediate to register traps and across
the REGIMM family is inferred.

For CACHE, only Index Load Tag D participates. The
[three LD pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L10799-L10816)
take seven clocks with an independent warm LD and eight if the load
destination matches either the base or the operation field. The middle
case emits LD A1 (register 5) despite its A0 label. Subtracting one clock
for LD implies six clocks for Index Load Tag D, including issue. The
[pair layouts](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8665-L8756)
also exercise delay slots. [NEC Table 19-1, note b](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf#page=622)
calls for an intervening instruction before MFC0 Tag. The precise TagLo
visibility edge remains unqualified.

Keep the narrower arithmetic, logic and shift rule after MFC0/DMFC0.
Applying the load rule to MFC0 Count followed by BEQ moves the
[Compare polling probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/compare.rs#L112-L155)
out of phase under this clock model. Its 50-Count case needs 16 loop
iterations. The physical pipeline edge remains unqualified.

A cached store holds the data cache for one PClock in writeback
([NEC §4.6.7](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf#page=111)).
When the next instruction accesses the data cache, add that clock
after the store, including after any fill. The [cached word pairs](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L191-L218)
cost 160–161 Count for 64 adjacent SW to LW or SW to SW groups
and 128–129 with an intervening NOP. The delay holds across distinct
lines. The [byte-store pairs](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L357-L385)
show it on hits and after clean allocation.

Apply the same resident kernel instruction limit as for load interlocks.
Check the successor's alignment and cached translation with the registers
after the store. A failed conditional store makes no data access.
An uncached transfer uses its existing service. CACHE operations and
unavailable instruction lines add no such wait. Extending the port
delay to other widths, merges, linked transfers and COP1 is inferred.
Fault timing and overlap with an instruction miss remain unqualified.

##### Multiply, divide and COP1 arithmetic

For cold cartridge execution, integer multiplication and division stall
the whole pipeline. [NEC Table 3-12](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf#page=76)
gives the required PClocks. The [pinned nemu64-test interlock probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L661-L761)
counts these clocks including the producer's own tick. Inserting NOPs
before MFLO adds their full cost.

| Producer | Total PClocks | Ticks owed after retirement |
| --- | ---: | ---: |
| MULT, MULTU | 5 | 4 |
| DMULT, DMULTU | 8 | 7 |
| DIV, DIVU | 37 | 36 |
| DDIV, DDIVU | 69 | 68 |

HI and LO change at the existing retirement boundary. The next instruction,
even an independent one, waits for all owed ticks. MFHI, MFLO, MTHI and
MTLO add no stall of their own. The nominal model sums the instruction's
fetch cost and execution stall. It does not resolve overlapping pipeline
stages or model hazards between HI/LO reads and later writes.

For COP1 arithmetic that retires on cartridge, the source operands
select the execution time. These totals include the retirement clock.
See [NEC §7.5 and Table 7-14](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf)
and the pinned [single](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L2395-L3280)
and [double](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L5423-L6296)
instruction timing cases.

| Operation | Single PClocks | Double PClocks |
| --- | ---: | ---: |
| ADD, SUB | 3 | 3 |
| MUL | 5 | 8 |
| DIV, SQRT | 29 | 58 |

A zero, infinity or NaN input shortens these operations to two clocks
when they retire. MUL also takes two for either normal operand with a
zero fraction, regardless of sign. SQRT of a negative finite input with
Invalid masked takes two. Cancellation to zero and overflow from ordinary
inputs do not select a shorter path. The original register values determine
the cost even if the destination aliases a source.

Conversions to word or long take five clocks, including ROUND, TRUNC,
CEIL and FLOOR and conversion of floating zero. The reverse conversions
take five clocks for nonzero integers and two for integer zero at the
selected width. CVT.S.D takes two and CVT.D.S takes one. See the same
[pinned conversion cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L3280-L8616).

The result and FCSR commit at retirement. Remaining ticks stall issue
under the same model as integer multiplication. Direct diagnostics retain
their retirement clock. On cartridge, record the encoded destination of
a retiring COP1 computation until another instruction retires or an
exception or interrupt redirects execution. A retiring computation or
comparison whose encoded `fs` or `ft` matches that register owes one extra
clock, including unary consumers with an unused `ft`. Stalls, request
boundaries and snapshots preserve adjacency. The extra clock delays the
next issue under this model. See NEC §7.5.6, Figure 7-9 and the
[pinned adjacent pairs](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L11360-L12592).
This does not model physical pipeline visibility, extra FR=0 alias
dependencies, condition forwarding or general faulting consumers.

A cached LWC1 has a separate one-clock interlock. Charge it at the
load for the following resident instruction in kernel mode. Inspect
the actual successor of a delay slot without fetching. Compare the
encoded FPR, including register zero. Count a match only once.

* [CLS1](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L1739-L1779)
  found 15–17 more Count for two adjacent loads to the same FPR
  over 32 iterations and 47–49 for four. Distinct FPRs and a load
  followed by an independent SWC1 were within one Count.
* [DTI1](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L1800-L1829)
  saves 16 Count by spacing a matching MFC1 in 32 resident records.
* [CLA1](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L1937-L1963)
  adds 32 Count in 64 iterations when ADD.S or MUL.S uses the last
  loaded operand. Model either input symmetrically. The probe varies
  the left input.

The wait is additional to a miss. The timing of the split, effects on a refused successor
and generalization across register modes are inferred. Other transfer
widths, operations and uncached producers retain their prior timing.
This does not resolve cold triple spacing or scanout contention.

##### Exception timing

On cartridge, integer overflow, taken trap instructions, and data
transfers with an address error or a TLB miss deliver synchronously
without retiring. The first
handler instruction waits five clocks. The pinned [JustFire cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L928-L1307)
report six, including one clock from the harness as detailed below.
Later cases [measure the same six](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/timing/mod.rs#L2323-L2457)
for stores and for aligned addresses outside the 32-bit or 64-bit
segments.
The older loads at virtual address zero run with whatever the TLB holds, so
Count alone cannot distinguish a miss from an invalid entry there. The later
cases clear the TLB first. Apply the miss timing across addresses, including
linked, merge and COP1 transfers. Store misses other than SW, SC and SCD
faults, and address errors outside kernel mode are inferred. This does not
time invalid entries, protection faults, CACHE, fetch or watchpoints. Warm
probes do not establish a separate cold-fetch cost on faults.

SYSCALL, BREAK and reserved primary opcodes 0x1c–0x1f wait four clocks.
This extends the [0x1c measurement](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L1309-L1317)
to its reserved block only. The [BREAK and SYSCALL probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L892-L927)
measure five clocks for entry including the harness clock and fifteen
for the round trip after subtracting all call and return overhead.
The [warm handler](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/exception_handler.rs#L93-L105)
retires eight instructions. Four entry clocks, eight retirements, the
MFC0 EPC to ADDI interlock and our usual extra MTC0 clock account for
fourteen. The two NOPs already meet NEC Table 19-2’s spacing for ERET.
The aggregate cannot independently determine both MTC0 EPC and ERET
latency. The [alternative split](https://github.com/wScottSh/ares/blob/be631f68f16b3e0129c91077012201362f4a1c0b/ares/n64/cpu/decoder.cpp#L21-L31)
of one and three clocks also fits the round trip.

We attribute the remaining clock to discarding the sequential instruction
after ERET, as for an untaken branch-likely. See NEC §4.2, the ERET
description and [Ultra's pipeline model](https://github.com/jeff-strutb/ultra/commit/42a9d41091a791dc1abcb10fe58a7ac70c1d15d3).
A successful cartridge ERET installs the target and updates COP0 at
retirement, with one tick pending before target issue. Direct diagnostics
keep their retirement clock. Applying this to all ERET redirects including
ErrorEPC is an inference. Isolated latency, speculative fetch and the
precise interrupt edge remain unqualified.

One console tail favors this split. In
[Accu64 SED1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/si.md#L1495-L1498)
the warm cached [handler tail](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/si_eeprom_irq_program.S#L164-L172)
stores a Count read to a resident line and returns with ERET to a
resident Count read. The stored stamp trails that read by 2–3 Count
across issue phases, so the path takes five clocks. With the store's
extra clock described above, one clock for the read and two for ERET
fit. The alternative split would take six clocks, a constant three
Count. No MTC0 lies between the stamps. This assumes that the CTR1
store interlock also holds in the handler and that the costs are fixed.
Without the store's clock the alternative would fit instead. Isolated
ERET latency stays unqualified. A `count_refill` test replays the tail.

On cartridge an unusable COP1 or COP2 delivers CpU without retiring.
The first handler instruction waits four clocks. In the pinned JustFire
harness, the opening Count read and call with its slot consume three
clocks and the harness subtracts two. The published five therefore leave
four for entry. See the [COP1 cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L1318-L1786)
and [MFC2](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L2259-L2265).
The COP2 timing applies the MFC2 observation to the same unusable path.
No operand access or floating execution cost precedes this wait.

For a COP1 computation or comparison that raises FPE on cartridge,
commit the exception registers, FCSR cause and vector PC at the existing
exception boundary. The destination stays unchanged and the instruction
does not retire. Before the handler can issue, the CPU owes the operation
clocks plus four ticks. Devices and Count advance during this wait, and
the remaining ticks survive a snapshot. For Unimplemented Operation in
the [pinned decode cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L1787-L2245),
an undefined function in S, D, W or L costs one clock plus four. Arithmetic
or conversion with an invalid W or L source format costs two plus four.
CTC1, reserved selectors and W/L comparisons retain untimed exception entry.

The [JustFire loop](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L294-L325)
samples Count before JALR and its NOP, then [samples again at the vector](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/exception_handler.rs#L90-L112).
The [two-phase measurement](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L554-L567)
subtracts two clocks and expects execution plus five. The first MFC0
already consumes one of those clocks in the model. These warmed probes
measure time to the handler sample. They do not locate intermediate
register changes within the hardware pipeline.

A source exception on a multicycle operation takes two execution clocks.
A result exception costs the selected execution time, including a short
power-of-two multiply. For conversion to word, the invalid range starts
above the signed bounds but magnitudes below 2³² still take five clocks.
At 2³² and above, or for subnormal inputs, the conversion takes two.
See the [conversion boundary cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L7502-L7796)
and NEC §§4.7 and 7.5.

##### Memory stall costs

Cold cartridge execution also charges the VR4300 memory stalls of
[#497](https://github.com/boburning/pinch64/issues/497). An instruction that
retires owes stall ticks for its accesses:

| Access | Stall ticks |
| --- | ---: |
| Base uncached fetch, load or unbuffered store | 38 |
| Uncached fetch from idle SP DMEM or IMEM | 29 |
| Uncached load from SP DMEM or IMEM | 27–28 after the port grant, plus one for immediate integer use |
| Uncached SP_STATUS word store | Posted, no extra issue wait |
| Uncached SP_STATUS or SP_DMA_BUSY word read | 21–22, plus any SP_STATUS readback delay on that register only and one for immediate integer use |
| Uncached DPC word read | 21–22, plus one for immediate integer use |
| Uncached VI, AI or SI register (SI_DRAM_ADDR, SI_STATUS) word read | 21–22, plus one for immediate integer use |
| Uncached MI word read | 11, plus one for immediate integer use |
| Uncached LW, LWU or LWC1 from installed RDRAM without pending store service | 39 on a known row change, 31 otherwise, plus any integer load interlock |
| Uncached store to installed RDRAM | Wait for a free slot |
| Instruction-cache line fill on a fetch miss | 44 |
| Explicit instruction-cache Fill (CACHE 0x14) | 44 |
| Data-cache load miss in installed RDRAM | 33–34 on the known row, 40–41 otherwise, plus one on picture lines for clean fills. See writeback overlap below |
| Data-cache store miss in installed RDRAM without a dirty victim | 37–38 on the known row, 45 otherwise |
| Data-cache store miss with a dirty victim in ordinary RDRAM | 45 within one bank, 43 across banks, plus any wait for prior service |
| Fallback data-cache fill | 44, plus 44 for a dirty victim |
| D-cache Hit Writeback (CACHE 0x19) | 4 on a miss or a clean hit, 10 on a dirty hit |
| D-cache Hit Writeback Invalidate (CACHE 0x15) | 4 on a miss, 6 on a clean hit, 10 on a dirty hit |
| D-cache Hit Invalidate (CACHE 0x11) | 4 on a miss, 6 on a hit |
| D-cache Index Writeback Invalidate (CACHE 0x01) | 4 for an invalid line, 6 for a clean one, 10 for a dirty one |
| D-cache Create Dirty Exclusive (CACHE 0x0d) | 4 on a dirty hit, 6 otherwise, plus 4 for a dirty victim |
| D-cache Index Load Tag and Index Store Tag (CACHE 0x05 and 0x09) | 5 |
| I-cache Index Load Tag and Index Store Tag (CACHE 0x04 and 0x08) | 6 |
| I-cache Index Invalidate and Hit Writeback (CACHE 0x00 and 0x18) | 5 |
| I-cache Hit Invalidate (CACHE 0x10) | 5 on a miss, 7 on a hit |

A demand fill also waits while the RDP works (5 or 6 ticks, see "Memory
traffic beside the RDP" under [MI and DPC](#mi-and-dpc)). An explicit Fill
does not.

##### CPU accesses to SP memory

The [Accu64 #1491 console runs](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory-map.md#L125-L157)
measured 1,917–1,922 Count for 128 extra CPU instructions in SP DMEM
and 1,918–1,922 in IMEM. At two clocks per Count, 1,920 implies 30
clocks per instruction, including issue. With code in warm cached RDRAM,
64 additional [dependent LW](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/fixture_sp_cpu_timing.S#L51-L75)
in either bank cost 894–898 Count over arithmetic, or about 28 clocks
per load. In [#1492](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory-map.md#L177-L219)
the [intervening NOP](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/sp_cpu_issuer_body.inc)
leaves 432–433 Count over 32 steps and 1,296–1,299 over 96 for a
cached issuer. Both imply 27 extra clocks. The corresponding SP-issued
intervals also include 432 and 1,296.

[Accu64 SPR1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/landing.md#L3745-L3771)
separates the six combinations of Count half and RCP phase on two
console runs. The [isolated LW](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/fixture_sp_read_phase.S#L63-L114)
and dependent XOR take 26 CPU clocks for SP_STATUS or SP_DMA_BUSY
and 32 for DMEM or IMEM. One in three openings adds a clock at all
four addresses. The slow phase moves relative to Count after writes.
The [paired and 32-load local chains](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/sp_read_phase.c#L148-L210)
take 62 or 63 and 962 or 963 clocks respectively, against 8 and 98
with arithmetic. The long-chain comparison uses phase minima.

Allow four issues and one immediate use clock in the isolated bracket.
This leaves 14 RCP clocks for the two registers and 18 for local RAM.
Use the DPC edge convention at issue or at grant for a held load. In
the chains the next LW issues 30 clocks later after a short response.
A long response takes it to a short phase after 31 clocks, so the
extra clock occurs at most once. In [RSD1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-execution.md#L1808-L1839)
SP_STATUS took 11–12 Count before use and 12–13 through a dependent,
independent or one-slot delayed ANDI. `boot::tests::sp_read_phase`
checks both probes with warm code and a guest Count observer.

Reuse the cached-load interlock for immediate integer use when the
consumer is a resident kernel instruction. The absolute phase against
other devices, mirrors, other supported local reads, other word loads
of the two registers and other consumers are inferences. Keep sampling
the registers at issue. The exact sample point and contention with
scanout remain open. Other SP registers keep the base uncached wait.

An uncached CPU word store to SP_STATUS acts at issue and can overlap
the next CPU instructions. In [Accu64 RSB1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-execution.md#L1853-L1899)
the opening MFC0, NOP, SW and SYNC take two Count, including when an
ALU instruction replaces the store. A [HALT release](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-execution.md#L486-L495)
between Count reads with only SYNC takes one or two Count.

Allow the next SP_STATUS word read to start its usual service no
earlier than six CPU clocks after the most recent such store. Include
commands that leave the bits unchanged. Use the RCP admission phase
at that later clock. In the [warm routes](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/fixture_rsp_vector_dma.S#L587-L616)
the direct LW follows SW by three clocks, or five with the branch and
slot on return from a detour. The extra waits of three and one put
the MFC0/LW interval at 26–27 and 24–25 clocks, matching 13–14 and
12–13 Count. One more independent instruction restores the isolated
11–12 Count. This delay changes response timing only. It does not
defer the register update or resample its value.

Those are absolute return windows. On the direct route the model
adds exactly three clocks over a no-store control starting at the
same phase, or one to two Count. The hardware comparison against
the corresponding controls reaches an extra three Count. The model
does not reproduce that full range.

Mirrors use the same port. Narrow and doubleword stores retain the
base wait. SP_DMA_BUSY reads and RSP MTC0 commands do not participate.
The window between the measured spacings, consecutive commands and
the extension to cold code or other word commands are model choices.
The [one-shot observations](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-execution.md#L1996-L2023)
constrain which DMEM stores and BREAK effects are visible. They leave
the internal release and forced HALT edges unresolved.

The [HFP1 spacing sweep](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-execution.md#L2042-L2077)
still distinguishes the model from hardware. The warm path from
release to forced HALT takes 6–21 CPU clocks. Its endpoints differ
by ten RSP ticks, so a linear worker with one store every two ticks
would complete five more stores at the last cut. Hardware reports
only three between the extremes (3–6). A constant shift of the
HALT edge cannot account for that spread.

Local loads keep the same cost while the RSP runs, and before a
transfer's first beat or once the port turnaround after its final beat
ends. In the DSV5
CPU-local subset of
[Accu64 ISD1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/contention.md#L34-L44), with the RSP running and an RSP-issued
eight-byte read in flight, a KSEG1 DMEM LW followed by SYNC took 13–14
Count more than a NOP at programmed taps before the beat (BUSY, old
word) and 18 Count after the next tap (clear). The model gives 27–28
ticks, 13–14 Count. At that next tap, +198 against +196 and +216, the
load returned the new word and took 27–28 Count more than the NOP. The
beat lands in the two Count between the first two taps, and the extra
13–15 Count end before the third. The model therefore keeps the DMEM
port for a turnaround of 30 CPU ticks (20 RCP clocks) after a
transfer's final inbound beat. A CPU DMEM read granted in that window
samples the word at the grant and starts its ordinary service when the
turnaround ends. Instruction fetches from DMEM and IMEM reads pay none,
and a cached poll projection declines to start inside the window. A
read held through the transfer is granted on the
tick after the final beat and pays the turnaround as well, before a
queued successor's first beat. With it, the #1040 single read below
takes 123–124 Count in our harness (108–109 without), against the
console's 132–133 with a different opening. In
the qualified no-DMA arm of #1040, with the RSP running, a DMEM load and
a dependent instruction took 15–16 Count; one unqualified cold boot of
that fixture recorded 38. The interlock while the RSP runs is
inferred.

During a moving transfer a CPU read can wait much longer. In
[#1040](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1114-L1146) a DMEM load at the +128 Count checkpoint of an
RSP-issued 2 KiB read took 132–133 Count, against 15–16 without DMA,
and returned with BUSY clear for a single transfer. With a chain of 256
512-byte successors it took just as long and returned with BUSY and FULL
set. The [revised sampler](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1193-L1218)
recorded 127–128 Count early and 74–92 for the chain at +2,048.
In [DLG1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1220-L1277)
even a word outside the DMA destination waited. In
[#1043](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1060-L1098)
an overlapping read could return the primary payload before the queue drained.

Model one owner at a time. After the first inbound DMEM beat, an
uncached CPU data read of DMEM waits until that request's final beat,
including gaps between rows. Sample the word before the successor's
first beat. Charge the ordinary load cost and any use interlock once.
The order within the handoff and the extension from RSP-issued RD_LEN
and CPU LW to CPU-issued transfers and the other supported reads of
that word port are inferences. Leave stores, IMEM and outbound DMA
alone. Fetches during RSP execution or SP DMA keep the base uncached
cost without evidence.

Check translation, alignment and Watch before waiting. Save the fetched
instruction and its fetch cost, since DMA can change even that word.
Keep the PC, delay slot and operands live until the grant. Each waiting
tick clocks timers, devices, DMA and the RSP as in a CPU stall. An event,
draw or refused RSP tick can split the wait, including on the last beat.
Resume the load ahead of interrupts and new dispatch. The destination
changes only at retirement.

`boot::tests::sp_dmem_read` checks data and order at individual cuts.
`sp_dma_timing` uses a warm Count observer for the early and late contrasts.
The [#1040 bands](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/src/rdp_end_extensions.c#L4470-L4489)
are broad. Exact launch, STATUS and read timing remain open. The model
still clears BUSY on the last beat, while ISD1's separate STATUS launch
saw BUSY at the +198 tap; the turnaround is placed on the CPU port only,
so RSP-side BUSY reads and the SBR1/#1038/#1039 fits are unchanged. The taps
bound its length to 26–34 ticks. Its use for CPU-issued transfers is
inferred, and the model gives none after a mid-transfer row or an
outbound transfer, which nothing measures
(`boot::tests::sp_clocks` replicates the taps with a CPU-issued beat).
The full IPL3 sequence remains unqualified.

##### Device register timing

[Accu64 #1531](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/rdp-commands.md#L3036-L3062)
measured 26–27 CPU clocks for a warm
[DPC_CURRENT LW and dependent XORI](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/rdp_current_response_program.S#L67-L82)
against four clocks with a register copy. START, END and STATUS share
the 13–14 Count range. After allowing one clock for immediate use,
21–22 extra clocks fit 14 RCP clocks with the same edge rounding as
data refills. The shorter
[RDO1 window](https://github.com/rcombs/Accu64/blob/187ab6bcfa9510d634246ff8f3a8b407c425f6f1/docs/qualification/rdp-texture.md#L1410-L1438)
with a dependent OR takes 12–13 Count.

Apply that nominal read service to the whole DPC word port. The exact
phase, counter registers, mirrors and other word loads are inferred.
Keep sampling at issue. The measurements leave the sample offset
within LW open. Active SP DMA can extend the observed window to
31 clocks. That contention remains unmodeled.

[Accu64 #1400](https://github.com/rcombs/Accu64/blob/187ab6bcfa9510d634246ff8f3a8b407c425f6f1/docs/qualification/timing-state.md#L5-L63)
contrasted warm VI and MI reads with matched ALU arms on two NTSC
boots, with scanout off or the aperture closed. Two producer slots
precede a middle Count read, two NOPs and an ADDU of both slots. With
the format off, one VI_CURRENT or VI_WIDTH read in either slot added
a median 10–12 Count, up to 13 in single samples, and two added 21–22. One MI_VERSION read added 5–6 and two
added 11–12. Moving the ADDU next to the reads added 0–1, and 0–2 in
one VI_WIDTH cell. [Accu64 #1401](https://github.com/rcombs/Accu64/blob/187ab6bcfa9510d634246ff8f3a8b407c425f6f1/docs/qualification/ai.md#L298-L329)
stamped Count after the producer. One AI_LEN or AI_STATUS read added
10–11 Count, with one 13-Count sample.
[Accu64 #559 v1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/si.md#L437-L471)
bracketed warm SI_STATUS reads between MFC0 stamps with a dependent
OR. They took 12–15 Count across the sweep, and −1 to +2 Count more
behind a posted PIF write than idle. Accu64 RDO1 measured a DPC read
in the same bracket at 12–13 Count, 12–15 in unscored pilots. The
model gives 12–13 there, the low part of the SI band.

VI, AI and SI reads use the DPC service of 14 RCP clocks with the same edge
rounding. No whole number of RCP clocks with that rounding fits both
MI bands at every phase. Seven gives two reads 10 Count at one phase,
and eight gives one read 7. MI reads take a fixed 11 CPU clocks, the
only fixed cost that gives both observed one-read values. Neither 11
nor 12 reproduces the observed two-read 12. Each read adds the load
interlock for an immediate consumer. `boot::tests::rcp_reads` checks
the slot, pair and adjacent contrasts on that schedule at all six CPU
and Count phases. The fixed VI_CURRENT and AI_STATUS poll skips
charge each iteration the phase-dependent cost that stepping would,
as do the SI_STATUS and PI_STATUS poll skips.

Extending the result to the other VI and AI registers, SI_DRAM_ADDR,
SI reads during an SI DMA, mirrors, the other MI registers, LWU and LWC1 is an inference. LL, LWL
and LWR keep the base cost. AI reads cost the same while a buffer
plays, as #1401 found in its enabled-active arm. Reads coincident with
an AI RDRAM fetch were not targeted. Visible scanout and SP DMA
contention, the SI posted-write difference and the individual longer
reads in the captures remain unmodeled.

[Accu64 PAR1](https://github.com/rcombs/Accu64/blob/2371ea9d394fed142944de1b10d6f8da6cc56c42/docs/qualification/memory.md#pi-register-returns-after-completion-and-ack)
and [PRP1](https://github.com/rcombs/Accu64/blob/2371ea9d394fed142944de1b10d6f8da6cc56c42/docs/qualification/memory.md#pi-register-pairs-after-dma-ack)
measure warm PI address and status reads after a completed and acknowledged
32-byte DMA on reciprocal cold console boots. The seven-clock dry body
becomes 28–29 CPU clocks for one independent read. The single-read extra
costs are 22/21/21, with a three-clock period and one phase rotation common
to the paired and triple reads. A second load's phase advances with the
first load's service. An immediate consumer adds one clock. For warm
cached code [PDR1](https://github.com/rcombs/Accu64/blob/2371ea9d394fed142944de1b10d6f8da6cc56c42/docs/qualification/memory.md#pdr1-pi-timing-register-return-and-immediate-use)
independently obtains the same nominal costs for measured PI timing words.

Use the existing 14-RCP-clock edge-rounded service for readable PI_DRAM_ADDR,
PI_CART_ADDR, PI_STATUS and domain timing register words (#2326, #1421).
`boot::tests::rcp_reads` checks a warm isolated guest, chooses one phase
rotation from the STATUS controls, and then compares literal pair/triple
results, timing-register reads, the immediate consumer and event/restore.
The known active DMA [PBR1/PEP1](https://github.com/rcombs/Accu64/blob/2371ea9d394fed142944de1b10d6f8da6cc56c42/docs/qualification/memory.md#pbr1-pi-bulk-register-read-cadence)
polls with 32 instruction slots are about 27 Count per iteration, consistent
with the nominal service. They also change the completion of a 128 KiB
transfer at the dense PI cadence relative to a matched MI poll; the
additional arbitration is unmodeled. Extending nominal service to all
readable domain timing words, mirrors, active transfers, other issuer
contexts and other ordinary word-load instructions remains an inference.
Straight IMEM's observed flat service and refresh excursions are not
qualified by this warm probe. Length, external bus-latch and unavailable
words retain the base cost. No DMA duration change or change to the fast
profile's fixed overrides is made; its exact device steps share this base
correction. This is a guest-timing change across builds, not equivalent
execution of old and new binaries.

##### Cache operations and clean refills

The [Accu64 #1524 console runs](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L1319-L1365)
measured 2,300 Count for a [warm loop](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/cpu.md#L395-L424)
invalidating the other 511 instruction-cache indices, with valid or
invalid tags. The four-instruction control took 1,022–1,023 Count.
At two clocks per Count, the opening read plus 511 laps of nine clocks
gives 4,600 clocks. This leaves five extra clocks per invalidation.
Apply that cost to all supported operand aliases.

[Accu64 ID 39](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L440-L477)
branches from a warm caller into each word of one instruction line,
with VI disabled and both neighbors resident. The call and return take 3–4 Count warm
and 25–26 cold. Paired differences span 21–23 Count across two NTSC
boots. Use the nominal 22 Count (44 extra CPU clocks) once per demand
fill. Independently, including the executing line in the 511-index
sweep above costs 2,322 Count, also 22 more than the disjoint sweep.
Extending this cost to sequential code, other mappings and busy
devices is an inference. The model omits the longer samples seen
[during AI transfers](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L324-L357).
A separate [beam-anchored VI test](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L376-L435)
measured cold calls of 28–29 Count with the display window closed
and 28–53 with visible scanout on both boots. The nominal cost
does not reproduce that baseline or the visible timing spread.

For a clean load miss, [Accu64 #789](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L1083-L1113)
measured 20–21 Count beyond a hot isolated LW. With unknown row
history use the midpoint of 40–42 extra CPU clocks. The [nemu64-test probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/cache.rs#L192-L285)
expect medians of 41 and 42 clocks including issue with VI off and
on, respectively, and means of 42.5 and 43.25. Attribute the nominal
one-clock increase to picture lines. [Cold-source copies](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L425-L444)
also cost more with the horizontal window open.

Sample the guest VI at issue. Require 16- or 32-bit output, nonzero
width, an open horizontal window and a line from V_VIDEO start up to
but excluding its end, truncating both to whole lines. This approximation
ignores horizontal phase, actual arbitration and refresh tails. Extending
LW timing to other load widths, regions and display modes is inferred.

The [128-line walks](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/cpu.md#L958-L994)
change page order or the immediate consumer alone. Their [quiet NTSC
measurements](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/access-state.md#L69-L75)
fit 22 RCP clocks on the same row and 27 for a row change into an
invalid cache slot. Round the CPU issue time to the nearest RCP tick
and completion up to a CPU tick at the 3:2 ratio. These service times,
rounding and phase origin are inferred. Keep the full load-use interlock.
Its effect on the next admission explains why the immediate consumer
adds 128 clocks hot and only a few clocks cold. A row change **and**
replacement of a valid clean line retains the 41-clock estimate. The
interleaved timing does not reproduce the measured means for the
8 KiB conflicts in nemu64-test.

[Accu64 IRB1](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L2339-L2369)
compares a register copy with an immediate independent SW and reload
after LW. One more backedge NOP keeps the register loop within one
Count of the warm spill loop. After subtracting each warm control,
removing the spill saves 46–49 Count when only the first load misses,
versus a difference of −1…+2 Count when only the last misses. Across
32 records the first result implies about three CPU clocks per miss.

Charge those three clocks with a clean RDRAM LW refill, including an
invalid index, when the next resident instruction is an independent
SW hitting a different data-cache index. Inspect the selected successor
after a delay slot. Require both instructions in the kernel I-cache
and the store aligned, cached and unwatched. Do not fetch, write or
deliver a future fault. The ordinary SW-to-load interlock still applies.
The exact split between instructions and extension beyond the measured
schedule are inferred. [DTI1](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L1812-L1829)
shows that scanout can reduce the spacing effect. The model has no
corresponding overlap with a display fetch.

A store that allocates a line also reads the row. In [Accu64 #1490](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L340-L384)
an isolated byte store with a clean victim adds 45 CPU clocks both with
and without an immediate hot load. Use 45 for unknown or changed rows.
The [128-line store walks](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/cop1_cases.inc#L20-L36)
take [574 more clocks than loads](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/access-state.md#L54-L61),
about three RCP ticks per fill. Use 25 RCP ticks on the same row with
the same rounding as loads. Apply the cache busy interlock separately.
Other store widths and mixed sequences are inferred. A dense four-word
store walk can run one Count long over the [last 56 lines](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1362-L1385).
The picture-line estimate for loads does not apply to stores.

Remember the most recent demand fill, idle uncached word read,
replacement writeback or modeled VI read in each [1 MiB bank](https://ultra64.ca/files/documentation/online-manuals/man/pro-man/pro04/04-03.html)
by [2 KiB row](https://n64brew.dev/wiki/RDRAM_Interface?oldid=5302#Bank_Status_Tracking).
Use installed backing offsets and exclude chip responses above the
eight tracked MiB. [Intervening hot loads](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1882-L1910)
preserve the advantage. It persists through a [125–126 Count gap](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L1181-L1218).
Apply no idle expiry. Save and hash the history,
including during the first fill's stall. Restore displaced history
on a refused fetch along with the instruction line.

After other CPU transfers to a bank, treat its row as unknown.
Conservatively forget all banks on fallback dirty replacements, MI Repeat,
chip reprogramming and possible SP, SI, AI or PI DMA service.
The history supplies no RI_BANK_STATUS bits.

**Dirty replacement and overlap.** A dirty victim and the requested
line must both resolve in stable, identity-mapped RDRAM. Otherwise
retain the fallback cost. The victim bytes still publish at issue.
Model the fetched page followed by the victim page in the timing
history. In [fixed-admission probes](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1825-L1857)
the hot row switches from the incoming page to the victim page after
a dirty eviction. An [intervening cold refill](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1882-L1910)
removes the effect. A [separate age sweep](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L2365-L2400)
retains it through the last measured gap of 193–195 Count.

An [isolated SB](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L367-L385)
normally takes the same time with a clean or dirty victim. Yet the
[64-line placement tests](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L5-L28)
show sustained pressure. From line 8 to 64 the same-bank pair takes
about 1,974 Count, or 47 RCP clocks per line. Separate banks take
1,470 Count, or 35 RCP clocks per line. Their two first lines together
save 1–5 Count. Estimate one Count less on each separated store.

Reserve the next D-cache fill from the current dirty fill's admission
for that interval. Preserve the half CPU clock between reservations.
Charge only the remaining wait, rounded up, before another ordinary
fill. Cache hits and independent work can proceed. A load switching
away from a written row takes at least 44 extra clocks including that
wait. In [Accu64 #1362](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1987-L2002)
the dependent bracket takes 32 Count at 26 Count separation and 24 at
34. The warm bracket uses four CPU clocks. A 41-clock load plus the
remaining 19 or 3 clocks accounts for both. The floor also fits
[spaced refills](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L2092-L2115).
The shared reservation, half-clock phase, intermediate ages and
extrapolation to other widths and placements are inferred. This does
not schedule publication, KSEG1 traffic, I-cache misses, explicit
CACHE operations, DMA, scanout or refresh against that reservation.

For Index Writeback Invalidate D, [Accu64 #32](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L694-L726)
measured 2,561–2,562 Count on 512 clean lines. The [timed loop](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/dcache_index_program.S#L108-L117)
has three opening clocks and four instructions per line. At two clocks
per Count this leaves six stalls per index. Apply the same base to
supported uncached aliases by inference. An invalid index takes four, from
the base timings below. The
[spaced sweep](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L644-L675)
adds 31–33 Count for 16 dirty lines 32 indices apart. Charge four more
clocks per dirty victim, consistent with the [short controls](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L156-L168).
Use the indexed victim's tag for publication even if the operand tag
differs. The memory effect remains on issue.

For a dirty index answered by stable identity-mapped RDRAM, estimate
overlap from the [blank-window spacing sweep](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L150-L168).
Four adjacent dirty lines add 9–11 Count over clean, sixteen add 93–95.
The difference of the midpoints gives an interval of 21 CPU clocks
per line including seven for the clean instruction. Each such writeback
adds 21 clocks of service. Wait for any earlier service beyond 26
clocks before admitting it. Three uncontended instructions take 33
clocks, leaving 30 clocks in service. Four more clocks on the fourth
give the observed ten Count contrast. Age the balance through all
elapsed guest time. This models admission only. No extra drain on SYNC,
clean operations or accesses outside this sequence is inferred.

With four, eight or sixteen intervening NOPs the predicted 16-line
surcharges are 64, 34 and 32 Count. In the independent looped sweep
with three other instructions per index, the leading 16 add 71–72 Count.
This fits the [late 71–73 Count opening](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L644-L666).
The early 102–103 Count peak remains missing. All 512 lines dirty
predict 5,361 Count against 5,419–5,458 measured. This estimate
does not establish a hardware queue depth, the visibility edge for DMA,
interaction with other transfers or contention from scanout and refresh.

For Hit Writeback Invalidate D, [Accu64 #1418–1420](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L99-L183)
compared [two resident lines](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/src/dcache_hit_vi_work.inc#L164-L206)
against a control with NOPs in both CACHE slots. Two clean hits added
six Count in either opening phase. Each dirty line added two more
Count in either position. At two clocks per Count, each hit therefore
uses the same six extra clocks as the indexed operation and four more
if dirty. Replacing the following NOP with SYNC left the contrast
unchanged.

nemu64-test measures the [base of every CACHE operation](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/timing/cache_instruction_timing.rs#L92-L120)
except Fill, on a warm loop with nothing to write back. Including the issue
clock, the data cache takes five for a hit operation that misses and for
Index Writeback Invalidate of an invalid line, six for either tag operation
and seven for Create Dirty Exclusive on a clean line it already holds. The
instruction cache takes six for Index Invalidate and for a hit operation
that misses, and seven for either tag operation.

Accu64 measures three groups with exact clocks:

- [HWI1](https://github.com/rcombs/Accu64/blob/d5bf30a74363b2a7cfa49a175589d2b93b7ab457/docs/qualification/cpu.md#hwi1-hit-writeback-invalidate-d)
  runs both hit writebacks over up to 25 lines. Each lookup adds four clocks
  to a NOP and each dirty line six more. Hit Writeback Invalidate adds two
  more on a clean line. Four adjacent dirty lines issue as fast as four
  spaced ones.
- [HCM1](https://github.com/rcombs/Accu64/blob/d5bf30a74363b2a7cfa49a175589d2b93b7ab457/docs/qualification/cpu.md#hcm1-hit-d-cache-writeback-and-i-cache-invalidate)
  finds two more clocks for Hit Invalidate I on a line that is there.
- [Rows 1668 and 1669](https://github.com/rcombs/Accu64/blob/d5bf30a74363b2a7cfa49a175589d2b93b7ab457/docs/qualification/cache-operation-costs.md)
  take five clocks for Create Dirty Exclusive on a dirty line and seven on
  an invalid one. They also confirm the tag loads and Hit Writeback I.

The rest is inferred. An uncached operand address takes the same time as a
cached one. Hit Invalidate D takes seven clocks on a hit, as the other
invalidates of a clean line. Create Dirty Exclusive on another line takes
the same as a writeback invalidate, dirty victim included. Hit Writeback I
takes its miss time on a hit and charges nothing for its transfer. Dirty hit
writebacks share the service of the indexed operation above, which agrees
with HWI1 and slows only longer or denser trains than it measured. The longer
uncached read that HWI1 finds after four adjacent dirty lines isn't modeled.

The comparison isolates the CACHE cost. Using the earlier operand for
OR and the retained Count for SUBU distinguishes the four and three
Count NOP controls. Two subsequent uncached stores and SYNC add
only one or two Count, as on the console.

##### Uncached RDRAM transfers

For an uncached LW to installed RDRAM, the
[pinned VI-off probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/cache.rs#L339-L381)
expects a median of 32 clocks including issue, with no consumer.
The [historical run before refresh suppression](https://github.com/rcombs/Accu64/blob/2db2f5c93b2175c46218c68480bb044a0002dbca/docs/memory.md#L76-L84)
of [Accu64 #918](https://github.com/rcombs/Accu64/blob/2db2f5c93b2175c46218c68480bb044a0002dbca/src/memory_programs.S#L136-L165)
measured [1,058–1,101 Count](https://github.com/rcombs/Accu64/blob/2db2f5c93b2175c46218c68480bb044a0002dbca/docs/landing-reference.txt#L40-L45)
for 64 dependent LW. With five other clocks the minimum is consistent
with 33 per load. Use the existing one-clock resident consumer interlock
for these integer reads.

The [Accu64 #1473 dependent LW](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/memory.md#L1096-L1109)
scores 17–18 Count on a primed page and 21–22 after a prime on an
adjacent page. Charge eight more CPU clocks on a known page change.
An idle word read also primes the next cache fill. In the
[RAP1 age sweep](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L2365-L2400)
a cold cached LW on that page takes 3–4 Count less than one on another
page in the same bank after an uncached LW. Infer the same service for
LWU and LWC1. Retain the 38-clock base stall and any wait while buffered
stores are still in service, even after a slot frees. These reads leave
the row unknown. Linked, merge and other widths retain their prior costs.

The [VI-on probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/cache.rs#L288-L332)
expects a median of 36 clocks in the same 1 MiB region as the display
and 32 elsewhere. The two measured operations can see different row
history. [Accu64 #1509](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1068-L1110)
finds a first-load delay that need not repeat on subsequent reads.
The nominal VI requests below can displace the CPU page. A subsequent
CPU demand on the VI page uses the unknown-history cost. Treating a VI
request as a fast CPU prime undershoots the [cached conflict minimum](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/cache.rs#L209-L235).
Exact service after a dirty eviction and competing traffic remain
unqualified.

The [VR4300 write buffer](https://hack64.net/docs/VR43XX.pdf#page=120)
has four entries. A successful uncached store to installed RDRAM with
MI Repeat and Upper off reserves a slot. An available slot adds no
stall, including for the [one through four consecutive stores](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/timing/mod.rs#L8617-L8669).
An uncached data load from that RAM waits for all prior slots to clear
in addition to its base cost, including on a distinct address. SYNC
does not drain them. See NEC §§4.9, 12.6.3 and pp. 254, 524.

Use the following nominal service model for idle RDRAM. Each request
starts at issue or at the end of the previous service, whichever comes
later. It occupies 11 system clocks for one through four bytes and
12 for eight. [SysAD transfers](https://hack64.net/docs/VR43XX.pdf#page=309)
use two data beats for eight bytes and split five through seven bytes
into two single requests. Assume each request needs its own slot.
A slot becomes available seven system clocks before service ends.
Retain half-CPU-clock precision across stores and round any resulting
wait up to a CPU clock. Include a split store's second request in the
same instruction's stall.

These rates are inferred. [Accu64 #1514](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/rdp-commands.md#L1357-L1389)
measured 2, 3, 5 and 40–42 CPU clocks for 1, 2, 4 and 7 SW with idle
DPC. A [64-SW window](https://github.com/rcombs/Accu64/blob/51ef547bb4690086b2d76da20f7345dcf0bcf949/src/memory_programs.S#L136-L202)
with refresh enabled reached [492 Count](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/landing-reference.txt#L52-L57).
With first vacancy F and spacing S, the two longer windows take
`2 + F + 2S` and `5 + F + 59S` CPU clocks. F = 6 and S = 16.5 give
41 and 984.5. The same service for SB and SH is an assumption. With
one more bus cycle per SD, eight additional warmed doublewords cost
72 Count, inside the [quiet #858 range](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L2548-L2593).
The 301- and 309-doubleword windows still finish early.

Keep byte and hidden-bit publication at the store's issue tick. Only
timing debt persists. Loads still sample at issue. The four deadlines
age through stalls, events and skipped ticks. Preserve them across
interrupts and snapshots. This leaves actual DMA visibility, overlap
with cache writebacks and fetches, refresh and contention unqualified.
For example, active DPC stretched the seven-store observation to 55–88
clocks. Other uncached destinations retain their former timing.

##### Cached polling loops

A cached kernel loop polling the low two PI or SI status bits can
advance by whole taken iterations before the next event. The uncached
status load, mask, branch and NOP or cached doubleword load in the
delay slot must leave registers and caches unchanged. If the delay-slot
load writes the base or destination register of the next status load,
step normally to charge the extra load interlock. A loop waiting for
VI_CURRENT to equal an immediate can advance under the same conditions
with an uncached word load, XORI, branch on nonzero and NOP. The next
VI line always bounds that wait, including when interrupts are masked.
Each iteration advances time by 26 or 27 ticks, from four issue ticks,
the VI read service at its phase and the XORI interlock, and Random by
four retirements.

A full AI FIFO can hold a cached kernel loop at the uncached AI_STATUS
load, BLTZ and NOP. The complete sign-extended word must match the
destination register. Each iteration advances time by 25 or 26 ticks,
from three issue ticks, the AI read service at its phase and the BLTZ
interlock, and Random by three retirements. The next audio sample bounds the wait.

These status waits require an idle RSP and no SP DMA, or a local RSP
lead that already covers all elapsed ticks including stalls. A load
spanning a device event still samples on issue and owes its remaining
stall after the event.

A cached kernel BEQ, BNE, BEQL or BNEL back to itself can wait on a
word loaded in its delay slot. Both instructions must hit, the branch
must be taken and the aligned, unwatched KSEG0 LW must hit a resident
RDRAM data line. The branch must read the LW destination, which cannot
be GPR 0, and the sign-extended result must already equal that register.
The shortcut declines MI Repeat and MI Upper, preserving the pending
draw guard even when an ordinary cached access would be legal.
The cache supplies the value even if DMA changes backing memory.
Two retirements and one load interlock take three cartridge clocks.
Only retirements advance Random. A stop can leave either the branch
slot or the interlock pending.
Keep RSP, DMA, device and interrupt service at their ordinary clocks.

For a longer cached kernel poll, follow up to 128 resident integer
instructions including calls and delay slots. Replay whole iterations
only if the path returns to its entry with the same registers, Status,
COP0 write latch and resident data, including dirty bits. Simulate
overlapping stack accesses on copies of the lines. With the RSP and SP
DMA idle and no local lead, aligned KSEG1 LW can also read SP_STATUS,
SP_PC, DMEM and IMEM. SP_PC retains its base wait. For SP_STATUS and
the local loads, track load interlocks and compute the issue clock
of each read for all three possible starting phases. Whole iterations
can differ in length. When a phase repeats, the sequence of costs
repeats too. Decline a loop that reads SP_STATUS while a recent CPU
command could still delay the first read. Skip only complete iterations.
Use the final iteration's start and phase for a stored timestamp.
Exclude side effects such as the semaphore read.

While the RSP has already clocked a run of local instructions, the
same proof can cover shorter loops too. Require at least one aligned,
unwatched KSEG1 LW of SP_STATUS and decline all other uncached reads.
No local tick changes that register. Stop by the last clock covered by
the lead, including all CPU stalls. The next RSP issue could be BREAK,
a status write or a DMA start. An instruction that needs SP memory or
the RSP PC still takes the ordinary path with replay.

A short caller may start with an immediate argument and return from a
JAL directly to the loop branch, or test the result first during a
local lead. The link suggests when to inspect the body. If a caller
fails the check, the same request may defer a retry at that PC.
Ordinary execution continues. Each successful skip needs a fresh proof.

On the timed CPU, a Count sample can bound this proof. For
`SUBU r, deadline, r` followed by `BLEZ r`, the signed word difference
at entry must be positive. End the window at its first possible zero,
including Count wrap and the phase after a write. The subtraction must
overwrite the sampled register and the branch slot must replace the
difference with a constant. This leaves no delayed Count writeback.

One dirty cached word may change. An independent MFC0 Count can feed
a single SW after a gap and before its destination is overwritten.
Leave an adjacent SW of the sample to ordinary issue. Reject any other
use of the sample, any surviving sample or any other access to the word
on the path, even before the store. That earlier access could see the
previous iteration's write. Recompute the final stored value at the
last MFC0 issue clock, including all prior stalls. Update only the
resident word. An event or timer during a partial iteration still
observes ordinary execution.

##### Fetch, cartridge access and stall service

An explicit Fill reads a whole instruction line even for a resident tag.
In [Accu64 #1528](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#explicit-i-cache-fill-service),
the lower timing band rises by 24 Count per additional Fill against
2 Count per NOP iteration on two cold boots of an NTSC console. The difference
gives 44 CPU ticks for both repeated and successive lines. This models
the marginal service cost. The full loop remains about four Count early
for each measured burst length (1, 2, 4 or 8). The source of this fixed
difference, refresh tails and timing against pending DMA remain open.

For an uncached PIF RAM load, use 1,999 stall ticks instead of the base
38, plus any wait for the current SI DMA or a recent direct store. See
[cartridge SI](#cartridge-si-eeprom-and-controller-pak) for the timing evidence.

For an uncached CPU data read served by the ROM image on an idle PI,
use the longer of the base 38 ticks and the programmed PI word transfer.
Even a byte or halfword load reads two halfwords starting at the
halfword-aligned bus address. Use the same page setup and pulse/release
clocks as the PI write latch and round the total up to whole PClocks.
There is no DMA buffer service charge. A concurrent instruction fetch
keeps its own cost. Fetches, forwarded writes, reads during DMA and
other PI devices retain their previous timing. The read still takes
effect on issue. This models CPU waiting without adding bus arbitration.

The [pinned ares PI read](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/bus.hpp#L55-L68)
also separates the busy latch from a two-halfword read but uses a fixed
delay. The [libdragon timing comparison](https://github.com/boburning/pinch64/issues/497#issuecomment-7667709835)
supports the nominal domain cost for misaligned reads. Filesystem timing
remains outside the tested tolerances.

The base uncached access and fallback data-cache fill
use the interlock constants (`cycles_to_stall`) of the
pinned [CEN64 VR4300 model](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/fault.h#L15-L17)
([use](https://github.com/n64dev/cen64/blob/e0641c8452a3ae8edcd2bf4e46794bb4eaafc076/vr4300/fault.c#L280-L398)).
CEN64's pipeline restart may add about one more cycle to each, which is not
modeled. CEN64 writes a dirty victim back inside the fill's interlock. The
fallback write-back costs follow ares, which charges a write-back apart from
the fill ([`cpu/dcache.cpp`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/dcache.cpp#L6-L17)),
at CEN64's fill magnitude. The same ares
[CACHE handler](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L220-L243)
calls that timed write-back on dirty hits for both explicit operations,
where the console takes far less.
Pinned ares agrees in magnitude but differs in detail: 20 for an uncached RCP
read and none for uncached RDRAM ([`memory/io.hpp`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/io.hpp#L3-L8)),
48 for an instruction fill (superseded here) and 40 for a data fill.
These software estimates remain provisional where console measurements
are unavailable.
One observable consequence is checked privately. Retail
libultra boots that call `osContInit` before `osCreateViManager` need guest
time past 500 ms at that check, which one tick per retirement does not
reach.

Most accesses occur at retirement and stall the next issue.
Instruction refills before MFC0 Count can delay the read itself.
Count, devices, DMA and the CPU-clocked RSP
advance through stall ticks. Random stays fixed and interrupts wait
until service ends. A request can stop between stall
ticks, and the owed count is guest state. An instruction that faults or
stops before effects incurs no memory stall. An instruction-cache line
filled for an instruction that then takes an exception stays filled, uncharged.
A failed SC that makes no access charges nothing. Run budgets and reports count
retirements, not stall ticks. Other profiles keep one tick per retirement.

While the CPU owes [stall ticks](../crates/pinch64-core/src/reference.rs)
and SP DMA is active, reference execution can
service the transfer through a request event, strictly before the
next device or Compare deadline. Every CPU tick still advances DMA
before any due RSP issue. Only beats need the current RDRAM mapping.
Even a countdown tick invalidates RI read history. A local issue
fetches its word after DMA, so it sees an IMEM write on the same tick.
Return to ordinary RSP service for a nonlocal word or the last beat.
A failed RSP issue remains owed without repeating the DMA tick.
Integer IR continues to step one CPU tick at a time.

Inside that service or a cached CPU wait, the RSP can repeat a
[busy poll](../crates/pinch64-core/src/rsp.rs) while its code and
the busy bit are stable. Start at MFC0 of SP_DMA_BUSY into a nonzero
register with no history, wait or owed word in the pipeline and
single-step off. A lap sets the flag its last issue leaves. Check the live
IMEM words for BNE of that register against zero in one of two loops.

- Outside a slot, BNE returns to the read and has a NOP slot.
  The read, two interlock cycles, branch, slot and taken-branch idle
  cycle take nine CPU ticks for three issues.
- In a taken slot, the saved target must be the preceding word,
  a BNE back to itself. The read, taken-branch idle cycle, one
  interlock cycle and branch take six CPU ticks for two issues.
  The same slot is then due with the same target.

Fit whole laps within the CPU window and strictly before the current
row's final beat, accounting for the phase of the five-beat pattern.
Inbound IMEM transfers, partial laps and the fallthrough slot when
the branch sees zero use ordinary issue.

After the first tick of a poll, DMA can advance its countdown and
transfer consecutive beats together when no other master can observe
the intermediate bytes. Require a contiguous DMEM span and stable
identity mapping over installed RDRAM. Keep the residual countdown,
DMEM ownership, hidden bits and audio observations of every write.
Use individual beats for bank wraps, IMEM, mapping exceptions and
row transitions. The next RSP issue still sees its own tick's DMA
first.

##### Resident instruction runs

On the timed CPU, reference execution can
[retire a run of resident instructions](../crates/pinch64-core/src/reference/resident.rs)
between observations. Every issue checks the live instruction cache in
kernel mode. Register instructions, control flow and aligned integer or
COP1 transfers to resident data lines need no bus service. KSEG0 must
be configured for caching. In 32-bit mode with ERL clear, the run can
also use mapped addresses below 0x80000000. Recheck the translation on
each access, including cacheability and store permission.

A KSEG0 data miss can retire in the same run when each installed RDRAM
byte maps to its own physical address at stable current, the requested
line and any dirty victim lie in that RAM, and deferred RDP output, if
any, could neither write the line nor read or write the victim's line. The
stepping fill would stop for the host to publish exactly in that case.
Use the ordinary fill at the issue tick, including dirty writeback,
hidden bits, row history and the resulting wait. An SW that writes back
over its successor still fetches the old instruction first. Leave mapped
misses, watch matches and other bus configurations to ordinary stepping.
CACHE Index Writeback Invalidate D with a KSEG0 operand retires under
the same conditions, except that no RDP output may be deferred, as in a
whole-cache writeback loop. It uses the
ordinary operation at the issue tick, including the dirty victim's
writeback, hidden bits and both stall terms.

An aligned SB, SH, SW or SD through KSEG1 can also retire in this run.
Require an installed RDRAM range under the current chip selection, no
watch match, neither MI Repeat nor Upper, and no deferred RDP output.
Use the ordinary posted store at the issue tick, including SW overlap
with an instruction fill, hidden bits, row history and store-buffer
admission. A store leaves cached data aliases alone. The next device
deadline includes VI reads. The store cannot pass one or change a
device deadline. Uncached loads, registers and unanswered transfers
stay on the ordinary path.

MFC0 can sample Count at the current issue clock or read Status. No
continuing instruction can change interrupt eligibility or read Random.
Advance Random once for the total retirements. An exception ends the run
before retirement and uses the ordinary exception path.

Stop before the next timer, device or request deadline and never exceed
an existing local RSP lead. Without a lead the RSP must be idle. SP DMA
prevents entry. A stall consumes clocks without retiring work. If the
whole wait cannot fit, leave the debt for ordinary ticking. Preserve
idle and loop dispatch boundaries. A requested stop PC, watch match,
instruction miss, ineligible data miss or unsupported operation still
uses ordinary stepping. Integer IR keeps its individual ticks.

##### RSP execution ahead of the CPU

Reference execution may clock a CPU-clocked RSP ahead of the CPU. While
the RSP is running without SP DMA, single-step or a pending tick, a
request can clock up to 1,536 CPU ticks of local work at once, never past
the request's event. XBUS does not prevent a lead: the DPC fetches
commands only at a DPC write, so an XBUS fetch reads DMEM after the CPU
catches the lead up or at the RSP's own full tick. Local issues change
only SP local memory and RSP state. They include MFC0 from SP registers 0–7, including
the semaphore test and set, and MTC0 to the two DMA address registers and
the semaphore. Length writes start DMA and status writes can halt or
signal, so both require a full tick, as do BREAK and DPC moves other
than a read of DPC_CURRENT that FREEZE leaves known. A local word that
pairs with one of these, or with a following read of DPC_CURRENT, also
waits for that full tick.

Microcode polls DPC_CURRENT while it waits for the RDP to drain an RDRAM
command buffer. Only a DPC write changes what CURRENT reports at a tick,
and a lead ends before any. At its start the lead copies the DPC intakes
whose first tick falls on or before its last possible tick. A replay
can only be shorter and uses that same copy. Device ticks during the lead
may retire intakes that earlier ticks still report.
A lead clocks the common poll loops (the read, an optional LW of the
value to compare with, then BEQ back to the read with a NOP slot) by
whole laps. After a read whose lap is certain to branch back, it keeps the
RSP state. Once the state after a read and its issue phase match those
one or two laps earlier, every later lap repeats them exactly while
CURRENT holds. The lead then advances through the laps that end before
CURRENT can change or the window ends, and issues the next read as usual.

A CPU read of SP_STATUS, including through a mirror, sees the same bits
throughout a lead. No local issue can change HALT, BROKE, DMA state,
SSTEP, InterruptOnBreak or the signals. Reading those bits has no side
effects, so the CPU pays the usual register access cost without replay.
Before any other CPU access to SP memory or registers (including a write
to SP_STATUS or a read of SP_PC), a DPC write or the end of a request,
a leading RSP returns to its saved state and replays to the CPU's tick.
Every observation and the state between requests therefore match clocking
one tick at a time. The lead's length is host scheduling state.

Integer IR stays in lockstep as the oracle for this equivalence.

##### RSP issue and pipeline waits

Under the CPU clock, an RSP tick issues one instruction or a pair, and
pipeline waits use ticks without issuing:

- A scalar-unit (SU) instruction and a vector-unit (VU) instruction at
  the next PC issue together, in either order, when the second neither
  reads nor writes a vector register or vector control flag that the
  first writes. SU covers scalar work, loads, stores, LWC2/SWC2 and the
  COP0/COP2 moves. For pairing, CFC2 and CTC2 use the low two bits of
  the encoded control index. Indices 2 and 3 both access VCE, but only
  index 2 conflicts with the VCE mask of VCH, VCL or VCR. This follows
  the pinned [ares operand table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/decoder.cpp#L25-L27).
  The console timing checks below do not distinguish those indices.
  Two false conflicts also prevent pairing. VNOP cannot follow an MTC2
  or LTV that writes the register in VNOP's VD field in the same tick.
  VMOV and all VRCP and VRSQ variants cannot follow a write to the
  register in their VS field in the same tick.
  A branch, jump or BREAK never starts a pair, but can complete
  one, and the next issue is alone: a delay slot, or after BREAK the
  first issue of the next task, even across a halt or a new SP_PC. So
  is the first issue after a taken slot when its PC is an odd word.
- A result from a scalar load, MFC0, MFC2 or CFC2 delays an instruction
  that reads it by two ticks when it issues in the next cycle, and by
  one tick when it issues one cycle later. Interlock and idle cycles
  count as cycles. ALU results and links bypass.
- A vector register written by an issue delays a read of it, including
  by a vector store or MFC2, by three, two or one ticks in the next three
  cycles. Vector control flags and the accumulator add no wait.
- A store, a vector store or a COP0/COP2 move waits while the issue
  two stages back was a load or a COP0/COP2 move.
- The delay slot of a taken branch is followed by one idle tick.

The waits apply in that order to the whole issue and elapse before it.
The pair's first instruction executes first. If the second is refused,
the first stays committed and the retry issues only the second, in the
same tick. Single-step issues one instruction. Idle ticks and an owed
second instruction are dropped when the RSP halts, and a new SP_PC
restarts the wait. The issue history, the idle count, the wait-paid,
owed-second, after-taken-slot and after-branch flags, and the
taken-slot flag are guest state: when any of them is set, the digest
appends `SPPL`, a zero, three stages of a load flag, a 32-bit late GPR
mask and a 32-bit vector-write mask, then the idle count and the five
flags in that order, with big-endian masks.
The manual test driver counts instructions and keeps no history. These
rules follow the
pinned ares [pairing check and pipeline](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/rsp.hpp#L154-L261),
[operand table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/decoder.cpp),
[issue loop and branch epilogue](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/rsp.cpp#L49-L104).
Ares runs the second instruction of a pair after a self-halting MTC0
as well. Pinch64 follows it. Pinch64 charges a wait before the issue,
where ares charges it after, so the waiting instruction's effects reach
the CPU up to three RSP clocks later than in ares. Total clocks are the
same, and no console evidence separates the two.

Accu64 RVI1 console captures confirm the pairing and vector waits. Its
twelve [resident loop bodies](https://github.com/rcombs/Accu64/blob/2546d50423723e879ed77f3d6879a3136830b1e9/src/fixture_rsp_vector_issue.S)
run 512 times before a SIG0 write. The [signed differences](https://github.com/rcombs/Accu64/blob/2546d50423723e879ed77f3d6879a3136830b1e9/docs/qualification/rsp-execution.md#resident-vector-issue-and-local-dependencies)
put a mixed scalar/vector body about eight clocks per iteration ahead
of a scalar body, a dependent VMADN/VMADH body 24 behind an
independent one, and an LQV used by the next word four behind a spaced
use. Reversed orders take the same time.
`rsp::issue_timing_tests` runs the same worker and bodies on the CPU
clock and checks each difference against the console interval. It also
checks that local windows with blocks reach the same state.

They matter for the X105 IPL3. Its RSP stage waits for the CPU to
release SP_SEMAPHORE after the 1 MiB game-code PI DMA, giving up after
0x200000 iterations of `bltz`, `mfc0`, `bnez`, `addi`. That is seven
cycles per iteration with the interlock and the branch bubble, but only
four without them. The four-cycle loop gives up before the modeled DMA
completes, and the game later finds the RDRAM words that the stage
should have written missing. See the
[N64-IPL decomp](https://github.com/decompals/N64-IPL/blob/928f59089c18a95cbffa59938a18fa6032c5d78c/src/ipl3.s).
Simultaneous bus arbitration needs separate timing evidence.

##### SP interrupts and single stepping

Both CPUs can set and acknowledge the latched SP interrupt with
SP_STATUS and control InterruptOnBreak. BREAK sets the interrupt only
when enabled. Clearing BROKE or disabling InterruptOnBreak leaves a
pending interrupt asserted. The latch contributes to MI_INTR bit 0.
MI_INTR_MASK controls the corresponding Cause.IP2 level and the existing
CPU interrupt boundary. An explicitly run RSP instruction can assert the
source before the next CPU run while leaving the VR4300 clock unchanged.
See [SP_STATUS rev. 5376](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376#SP_STATUS),
[MI registers rev. 5753](https://n64brew.dev/wiki/MIPS_Interface?oldid=5753),
[pinned ares status commands](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/io.cpp#L120-L135)
and [BREAK behavior](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/interpreter-ipu.cpp#L54-L58).
SP_STATUS exposes SSTEP and accepts its separate clear and set commands.
A successful instruction in single-step mode advances the SP PC and halts
without setting BROKE or interrupting unless the instruction is BREAK.
Stepped MFC0 for the covered SP registers returns the sequential IMEM word
index, with the anomalous readback at `0xffc` still uncovered. Stepped
MTC0 discards the register write. Conditional branches stop before effects
in this mode because the documented hardware can choose the wrong path. SP_STATUS, the snapshot and the fingerprint retain
the flag. See [SP_STATUS SSTEP rev. 5376](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376#SP_STATUS).
Physical instruction timing remains outside the profile.

##### SP DMA timing

The [model](../crates/pinch64-core/src/sp_dma.rs) fits RSP-issued,
scanout-off measurements. Queued spacing and reuse for CPU starts are
inferences. [Run the focused checks and public fixtures](TESTING.md#sp-dma-timing).


Aligned uncached CPU words and RSP COP0 registers 0–6 access the same SP
DMA registers. RDLEN starts RDRAM-to-SP and WRLEN starts SP-to-RDRAM. The
address and size fields use eight-byte alignment. The SP cursor wraps
within its chosen bank, while the 24-bit RDRAM cursor adds the programmed
skip between rows. Reads expose the active or last completed cursors and
length. Both length offsets return the same value. The finished length
field reads `0xff8`, count is zero and skip is retained. One transfer can
be queued behind the active transfer. The status bits and dedicated
registers expose active and queued state. Writes to the read-only DMA_FULL
and DMA_BUSY mirrors retire without changing the transfer or queue on
both the CPU and RSP COP0 paths. Reprogramming a full queue remains uncovered.

A transfer started from idle publishes its first eight-byte beat 25
VR4300 ticks after the length write, counting the retirement tick of a
CPU start store. Later beats of a row follow five per nine ticks (see
below). A row's first beat comes at least 19 ticks after the previous
row's first beat and two after its last. A queued successor follows the
same rule, which is an inference. Cold-cartridge memory
stall ticks also advance DMA without retiring an instruction. Each beat
uses physical RDRAM and becomes visible after any CPU instruction's
effects on that tick. SP DMA follows PI DMA when both are due on the same
tick. The test RSP driver does not advance this clock. The transfer runs
while the RSP is halted and completion raises no SP interrupt. In this
reference, beats above installed RDRAM supply zeros on read and discard
writes. This enables the cold libdragon IMEM clear and does not prescribe
physical open-bus data.

The [RSP interface rev. 5376](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376#DMA_transfers)
describes the registers and estimates 3.7 bytes per VR4300 PClock cycle.
The [pinned nemu64-test cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/sp_memory/dma.rs)
exercise alignment, row counts and bank wrap through completion. The
[pinned ares implementation](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rsp/dma.cpp)
provides a register and transfer comparison and publishes whole rows at
its own scheduling boundaries. The pinned paraLLEl-RSP integration
helper clips bank-crossing lengths and completes DMA synchronously, so
it cannot provide the timed guest transfer.

The start and row cadence come from RSP-issued console captures with
scanout off. In [Accu64 SBR1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/contention.md#L81-L160),
an RSP DMEM load after an eight-byte RD_LEN returned the old word at
gap 15 and the new word at gap 16 in every observer order. Gap zero is
the first instruction after RD_LEN. In [ISR1](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/contention.md#L5-L79)
the earliest new word was also at gap 16, except gap 15 for the
bracketing observer with SET_SIG3 (a STATUS write) three slots before
the load, and old words still appeared as late as gap 22. ISD1 and DSV6
use a different harness and saw it at gap 18 only for the bracketing
observer with that STATUS write, and gap 19 otherwise with DRAM_ADDR
adjacent or SET_SIG0 between (DSV6 matches ISD1's SET_SIG0 row). In
ISD1 a NOP between DRAM_ADDR and RD_LEN moved both by two slots (gaps
20 and 21).
The model uses gap 16 and does not model the observer, STATUS-write or
schedule effects.
In the [fixed-address row geometry](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L497-L552),
2,048 bytes as 256 eight-byte rows took 2,013–2,355 Count longer than
one row across queue and observer choices. With Cause-only sampling 32
rows of 64 bytes took 6–110 Count longer. Four 512-byte rows overlapped
one row. The model's 19-tick row cadence fits these contrasts. The
fixture's queued arm, an eight-byte write queued behind the 2 KiB read,
overlapped the read alone. One trailing beat after 256 x 8's last
eight-byte row only weakly bounds the inferred successor rule.

Within a row the beats come two ticks apart, except that every fifth
interval is one tick: five beats per nine ticks, about 1.8 ticks per
beat. A 64-beat row saves 12 ticks over two ticks per beat.
[#1038](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1355-L1391) totals over 1,024 rounds give about 71.4 Count
per drained 512-byte in-page read. The test harness replicates that
read, but its RSP BUSY poll lap is nine ticks (4.5 Count), so it only
rejects rates more than one lap away: two ticks per beat gives 77, the
five-beat pattern 72–73. [#1040](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1114-L1146) bounds the rate from
the other side. At its +2,048 checkpoint the chained arm still had 223
of 256 successors to offer when its load bracket closed, at most +2,152
Count from the pre-release launch Count. The RSP offers a successor only
when FULL clears, so the 2 KiB primary and 31 512-byte successors, 2,240
beats, had finished within 4,304 ticks: under about 1.91 ticks per beat,
before any setup or row handoff. Two ticks per beat would leave about
225 successors to offer there; the five-beat pattern leaves 222–223. The
model's 1 x 2,048 transfer takes 484 ticks, about 242 Count, from the
length write. In [#1039](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L1279-L1300) an in-page read is about 64
Count longer than the NOP arm from release to IP2, which points to a
faster beat still. The load contrasts above do not reproduce either
complete program or reconcile them. The console's Cause-only read-arm
release-to-IP2
band for 1 x 2,048 is 273–330 Count, but its values are first Cause
samples at a 64-Count cadence, so 273 only bounds the IP2 edge from
above. `boot::tests::sp_dma_timing` checks the SBR1 gap, the row
contrasts and the #1038 read at six CPU phases, and `sp_dma`'s unit test
pins the beat schedule.

A CPU-issued transfer uses the same constants without its own
calibration. The CPU-primary [#1429 contrasts](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/rsp-dma.md#L588-L628)
fit 256 x 8 but put 32 x 64 above the model. Scanout contention (SBR1's
first new word moves to gap 21 with live VI), RDRAM layout and page
seams, refresh and arbitration beyond the CPU DMEM read hold remain
unmodeled (see the SP local memory costs after the uncached stall table).

##### Semaphore and RSP instructions

The CPU's word access to SP_SEMAPHORE and the RSP's MFC0/MTC0 for
COP0 register 7 share one bit. A read returns the previous bit and
sets it, including a read with a discarded destination. Any write
clears it. The bit is in the snapshot. The direct profile controls
the order of guest accesses through its run requests.

The RSP executes J, JAL, JR and JALR with one delay slot and targets
within IMEM. JAL and JALR expose the wrapped 12-bit return address in
their delay slot. JR and JALR select target bits 11:2 before the slot.
JALR samples its original source even when it is also the link
destination, as in the [pinned RSP register-jump probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_jr_jalr.rs).
BEQ, BNE, BLEZ, BGTZ, BLTZ and BGEZ
use the same pending-slot state. BLTZAL and BGEZAL sample the sign before
writing the wrapped return address to r31 on both paths, including when
r31 is the source. Control transfers inside a pending delay slot remain
uncovered.

The RSP's scalar ALU uses 32-bit wrapping arithmetic for ADD, ADDU, ADDI,
ADDIU, SUB and SUBU. It also covers register and immediate logical and
comparison operations, LUI, and the six word shifts. Variable shifts use
the low five count bits. SLTIU compares
unsigned after sign-extending the immediate. Results remain 32-bit and
writes to r0 are discarded. The table of DMEM readbacks also runs against
the pinned paraLLEl-RSP comparator.

Each RSP instance owns its 32 vector registers and the three accumulator
slices. MTC2 copies the low scalar halfword to vector bytes and writes
only one byte at element 15. MFC2 wraps its second byte to byte 0 and
sign-extends the result. VAND/VNAND, VOR/VNOR and VXOR/VNXOR route the
second operand by the element selector and write the destination and
low accumulator with the same result. VSAR selects high, middle or low
for elements 8, 9 or 10 and returns zero for the other selectors. These
instructions do not change vector flags.

VADDC and VSUBC write their wrapping result to the destination and low
accumulator. VCO records carry for VADDC, and borrow and nonzero
difference for VSUBC. VADD and VSUB consume the incoming low VCO bit
per lane, write a signed saturated destination, preserve the low 16 bits
of the unsaturated result in the low accumulator, and clear VCO. VABS
negates, zeros, or keeps the second operand according to the sign of
the first. Negating 0x8000 gives 0x7fff in the destination and 0x8000
in the low accumulator. VABS preserves the vector flags.

VLT, VEQ, VNE and VGE take their equal-lane rules from VCO, select one
source value per lane, and write the condition mask to the low byte of
VCC. They clear VCO and the high byte of VCC. VMRG uses the low VCC
byte to select its lanes and clears VCO. All five write the selection to
the destination and low accumulator. CFC2 and CTC2 access VCO, VCC
and the eight-bit VCE through their control register aliases. They
ignore the element field.

VMULF and VMULU round the signed fractional product into all 48 bits
of each accumulator lane. VMULF saturates the destination to the signed
16-bit range. VMULU maps negative results to zero and positive overflow
past the signed range to 0xffff. VMACF and VMACU add the doubled signed
product to the prior accumulator without a new rounding increment,
wrap at 48 bits, and then apply the same signed or unsigned saturation.
All four operations preserve VCO.

VMUDL, VMUDM, VMUDN and VMUDH replace the accumulator with
double-precision partial products. VMUDL keeps the upper half of the
unsigned product in the low slice. VMUDM and VMUDN multiply a signed and
an unsigned operand in opposite orders and return the middle or low
slice respectively. VMUDH places the signed product in the high and
middle slices and saturates the destination. VMADL, VMADM, VMADN and
VMADH add the matching partial product to the live accumulator and wrap
at 48 bits before destination saturation. VMADL and VMADN clamp the low
slice to 0 or 0xffff when the signed upper 32 bits exceed the middle
slice's range. VMADM and VMADH saturate the signed middle result. These
operations preserve the vector flags.

VMULQ adds 31 to a negative signed product, writes the rounded product
to the high and middle accumulator slices, and clears the low slice.
VMACQ updates the signed upper portion when bit 21 is clear. It adds
32 to negative values or subtracts 32 from values of at least 64.
VMACQ preserves the low accumulator slice. Both instructions shift
the accumulator right by 17, saturate to a signed halfword, and clear
the low four destination bits. They preserve the vector flags.

VRCP and VRSQ take a signed halfword directly from the selected VT lane.
VRCPH and VRSQH return the previous result's high half and latch the
selected source as the next input's high half. VRCPL and VRSQL combine a
pending high half with the selected source or use a signed halfword when
the latch is empty. Any computation clears the pending high half and
retains its new high output. Reciprocal and reciprocal square root use
the same latches. All six write one destination lane and copy routed VT
to the low accumulator. The upper accumulator slices and flags are
preserved. See the
[SGI programmer's guide](https://ultra64.ca/files/documentation/silicon-graphics/SGI_Nintendo_64_RSP_Programmers_Guide.pdf#page=76)
and the
[pinned divider tests](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_vmov_vrcp.rs).

VCH writes the high-precision clip conditions to VCC, records sign and
comparison flags in VCO, and records the opposite-sign sum of minus one
in VCE. VCL uses those flags to update the relevant VCC half from the
low-precision operands and clears VCO and VCE. VCR uses one's-complement
limits, sets both VCC halves, and clears VCO and VCE. All three write
the selected lane to the destination and the low accumulator.

VMOV routes the source into the low accumulator and copies one lane from
that routed value into the destination. The low three bits of the encoded
source-register field select the destination lane. VNOP retires without
changing vector state.

The reserved encodings 0x12, 0x16–0x1c, 0x1e–0x1f, 0x2e–0x2f and 0x38–0x3e
clear the destination and write the wrapped sum of VS and the routed VT to
the low accumulator. They preserve the upper accumulator slices and flags.
VNULL retires without changing vector state.

The published PureMetal revision 1.0 hardware checksums match the modeled
results for VSUM (0x1c), V30 (0x1e) and V31 (0x1f), including cases separated
from the seed multiplies and cases issued just after VMUDH and VMADN. The
pinned Nemu cases qualify the same values with three NOPs and report failures
with fewer in their sequence. The interpreter models the arithmetic effects
at retirement. The Nemu short-spacing discrepancy and other pipeline timing
remain unqualified.
[PureMetal probe](https://github.com/ajtaji/PureMetal-N64-Demo-Cartridges/tree/366c9afe65f5b56a2d928abc095d050f617b5aef/RspFuzz) ·
[Published hardware checksums](https://github.com/ajtaji/PureMetal-N64-Demo-Cartridges/blob/366c9afe65f5b56a2d928abc095d050f617b5aef/screenshots/rsp-fuzz.png) ·
[Pinned Nemu arithmetic tests](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_vector_arithmetic.rs)

LBV/LSV/LLV/LDV and SBV/SSV/SLV/SDV move one, two, four or eight
sequential DMEM bytes. Their signed displacement is scaled by the
transfer width. Bytes wrap within DMEM. A load stops at the end of the
destination vector. A store writes its full width and wraps its vector
source selector.

LQV/LRV and SQV/SRV share the DMEM byte port and use a signed
displacement scaled by 16. The transfers select bytes within one
aligned 16-byte block, with loads truncating at the vector end and
stores wrapping the vector source selector. See
[RSP CPU Core revision 5539](https://n64brew.dev/wiki/Reality_Signal_Processor/CPU_Core?oldid=5539)
and the pinned paraLLEl-RSP comparison.

LPV and LUV scale the signed displacement by eight. The source is a
16-byte window beginning at the effective address rounded down to eight
bytes. Start at the address within that window minus the vector element,
wrapping within the window. Read eight consecutive bytes, wrapping DMEM
itself at 4 KiB. Each byte replaces a whole lane after a left shift of
eight bits for LPV or seven for LUV. See the pinned
[load probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_vector_loads.rs#L456-L542)
and the [packed transfer cases](../crates/pinch64-core/tests/rsp_reference.rs).

#### PI and cartridge saves

The cartridge profile also exposes the PI timing fields for domains 1 and 2.
Aligned word MMIO recognizes their 64-byte register mirrors. Writes retain the
defined 8/8/4/2-bit fields; readback keeps undefined upper bits zero in this
test profile. A word write to PI_WR_LEN starts a Domain 1 DMA
from the attached ROM to installed RDRAM. The address registers retain
halfword-aligned addresses. Every transfer fetches full cartridge
halfwords. On a first buffer, the RDRAM address's low three bits reduce
the buffer capacity and mask the same number of trailing bytes from the
write. An odd trailing byte is masked on a short first buffer and
published when the first buffer reaches capacity or a later buffer
transfers the tail. RDRAM advances by the published bytes, rounded up
to an eight-byte boundary, while the cartridge advances by all its
fetched bytes. When the first buffer has fewer than eight bytes to the
RDRAM row boundary, the next buffer also uses the reduced capacity.
This can leave a gap even in the following aligned row. The complete
source and all RDRAM effects are checked before arming. In-flight address
and length reads remain outside the covered register operations.

The PI commits each buffer to its physical destination at its modeled completion
boundary. A buffer is bounded by 128 bytes and the current 2 KiB RDRAM row.
CPU cache contents are independent of these writes. The nominal bus cost
uses one address setup of `14 + LAT + 1` RCP clocks at the first address and
each new `2^(PGS+2)`-byte cartridge page, and `PWD + RLS + 2` clocks per
halfword. ROM DMA also estimates service for each destination buffer. It
charges four RCP clocks once at launch, six for a writeback burst and six
when a later burst opens a 2 KiB row. A burst writes its published bytes at
a nominal 350 MiB/s, rounded down to half CPU ticks.
This is the destination-service estimate from [ares #2139](https://github.com/ares-emulator/ares/pull/2139)
applied to Pinch64's existing cartridge page and buffer boundaries. Short
[console captures](https://github.com/rasky/n64_pi_dma_test/tree/fea460b063f6f3069c67ff8c6c200455f2224db0/data)
check the scale of the service cost. Masked-write timing, exact timing across
longer transfers, simultaneous RDRAM arbitration and destination service
timing for other PI transfer kinds remain unqualified.

The cumulative deadline uses three half CPU ticks per RCP clock and commits
each buffer at the first whole tick at or past the deadline.

PI_STATUS reports DMA busy until the last write and then raises the local
completion flag. Idle readback gives the advanced cartridge address, the
RDRAM address rounded up to eight bytes. During ROM-to-RDRAM DMA,
PI_DRAM_ADDR exposes the starting destination and advances with each
buffer's RDRAM publication. The pinned PI notes describe the RDRAM
cursor catching up as blocks write back. Libdragon's production IPL3
uses this register while its guest LZ4 and aPLib decoders wait for
streamed data. The aPLib fixture exercises fresh continuation from
the decoder's initial PI busy poll before the compressed bytes arrive.
PI_WR_LEN reads 0x7f except on
a last buffer of eight bytes or less, when it subtracts the starting
buffer misalignment. Status bit 1
acknowledges the local completion flag. A write to another supported register
while DMA is busy sets an error. Status bit 0 clears the error and cancels
the pending buffers, retaining committed bytes and the model's last
committed address cursors. Sub-buffer timing, in-flight cartridge address
readback, and in-flight DRAM cursor readback for other DMA targets remain
outside this slice. The local completion flag drives the MI PI interrupt source. See
[PI register and buffer behavior](https://n64brew.dev/wiki/Parallel_Interface?oldid=5761),
[hardware transfer captures](https://github.com/rasky/n64_pi_dma_test/tree/fea460b063f6f3069c67ff8c6c200455f2224db0)
and the [ares scheduling comparator](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp).

The normalized homebrew `ED` header selects a 32-KiB SRAM board when
the high nibble of ROM offset `0x3F` is 3. Direct entry and the
authenticated NTSC/PAL/PAL-M IPL3 profiles initialize this storage to `ff`.
`load_cartridge_test_program_with_sram` selects the same board with
caller-owned contents and takes precedence over a different header
declaration. PI_RD_LEN sends bytes from
physical RDRAM to SRAM and PI_WR_LEN receives bytes in the other
direction. Both use PI Domain 2 registers and the nominal deadlines
above. Transfers need even lengths. PI_WR_LEN (SRAM or FlashRAM to
RDRAM) may target unaligned RDRAM: the PI's RDRAM buffer handling does not depend on the
domain in the pinned ares `PI::dmaWrite`, so it fills and masks each buffer
as for a Domain 1 ROM read, whose unaligned shapes the hardware transfer
captures above qualify, dropping the same trailing bytes. Those captures
are Domain 1 only: no hardware capture covers an unaligned save read, so this
follows the ares model and the shared PI buffer, not an SRAM or FlashRAM
measurement.
PI_RD_LEN (RDRAM to SRAM or FlashRAM) accepts halfword-aligned RDRAM and
reads each halfword from the next RDRAM address, as the pinned
[ares `PI::dmaRead`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp#L1-L14)
and Mupen64Plus SRAM and FlashRAM DMA reads do. A retail game sends its
128-byte FlashRAM page from RDRAM low bits `0b100`, which supports that
shape and nothing more general. No hardware capture covers this direction,
and the pinned libdragon `dma_write_raw_async` documentation calls RDRAM
to PI transfers well-defined only for eight-byte-aligned RDRAM. Pinch64
splits such a transfer at eight-byte and row boundaries (ares has no
buffers here); the split decides when each part reaches the device and
what a cancel keeps, not the total duration. Open-bus and SummerCart64
write transfers still require eight-byte-aligned RDRAM.
Following the pinned ares RAM device, the board answers throughout Domain 2
Address 2 (`0x08000000–0x0FFFFFFF`) and an address beyond its 32 KiB
selects the aliased byte (offset modulo 32 KiB). A DMA that crosses the
end of the chip continues at its start when the request's Domain 2 PGS is
at most 13 (libultra's SRAM setting is 13), because each 32 KiB boundary is
then a PI page boundary where ares strobes the aliased address. Crossings
with PGS 14 or 15 are refused conservatively, even where a strobe would
land, as is a PIO word whose second halfword would pass the end. Sources
disagree on this decode, and no probe of an original board is available:
pinned Mupen64Plus and gopher64 mask SRAM addresses with `0xFFFF` (gopher64
reads zeros above 32 KiB), and the pinned SummerCart64 decoder maps its
32 KiB type linearly over `0x08000000–0x0801FFFF` with no alias. Some retail
games read all 32 KiB from offset `0x20` after loading a valid save, so the
request must be accepted; the 32 bytes past the chip are ares's model, not
established hardware behavior. These requests are validated through the
end of both windows when issued. Each buffer reads
physical bytes and commits at its scheduled boundary. Dirty CPU cache
lines remain separate from physical RAM. Resetting the PI preserves the
committed buffers and prevents later buffers from committing.
Idle PI_RD_LEN reads `0x7f`, and reverse DMA advances both address
cursors as in the pinned Mupen64Plus comparator. The pinned ares model
retains its reverse starting cursors and handles odd lengths differently.
`cartridge_sram` exposes committed bytes for the 32 KiB board. Uncached
CPU word, halfword and byte loads through the idle PI read SRAM using the
same board ranges as DMA. The complete PI word must fit the selected
range. The CPU extracts its original lanes and PI_CART_ADDR advances
past the two bus halfwords. Programmed stores place one word in the PI
latch using the ROM store lane rules. The first accepted store advances
PI_CART_ADDR, sets IO_BUSY and publishes to SRAM at the nominal Domain 2
deadline. Further valid stores while busy leave it intact. A covered SRAM
or ROM data read can consume an SRAM write latch early and commit its word
at the original store address. A pending ROM store still stops reads of
configured SRAM before effects. Aliases of the banked and 128 KiB
boards and combined physical bus arbitration remain outside this profile. See
the [physical memory map](https://n64brew.dev/wiki/Memory_Map?oldid=5763),
[libdragon DMA directions](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/dma.c),
[ares SRAM device](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/cartridge.hpp),
[ares PI DMA page strobes](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp),
[Mupen64Plus SRAM](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/cart/sram.c),
[gopher64 SRAM](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/device/cart/sram.rs),
[SummerCart64 PI decoder](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_pi.sv#L211-L230),
and [Mupen64Plus PI](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/rcp/pi/pi_controller.c).

The `ED` save nibble 4 selects 96 KiB of SRAM in three 32 KiB banks. The
bank windows begin at physical `0x08000000`, `0x08040000` and `0x08080000`.
Both Domain 2 DMA directions use the same alignment, buffer deadlines and
completion IRQ as the single-window board. The entire request must fit the
selected bank, including requests near the holes between windows.
`cartridge_sram_bytes` exposes committed storage in ascending bank order
for the banked variant. The cold save import uses the same order. See
[the pinned ares bank mapping](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/cartridge.hpp#L20)
and the [pinned SummerCart64 address decoder](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_pi.sv#L211).

The `ED` save nibble 6 selects the 1-Mibit SRAM profile, following the
[pinned libdragon header writer](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/tools/ed64romconfig.c).
The profile uses the contiguous physical window `0x08000000–0x0801ffff`
specified by the [SummerCart64 controller configuration](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/sw/controller/src/cfg.c#L243-L281)
and [address decoder](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_pi.sv#L211-L230).
Domain 2 DMA can cross internal 32 KiB boundaries within this aperture.
The committed bytes and cold save import use ascending address order.
The pinned ares cartridge loader agrees on capacity and uses a banked
decoder. The qualified wiring here follows SummerCart64. Its decoder
selects neither SRAM port at `0x08020000–0x0fffffff`. An idle programmed
read wholly in that range therefore returns the open-bus address pattern.
Programmed stores there use the PI latch without changing SRAM. A read
there can consume a pending PI store, including a write to actual SRAM
which still commits at its original address. A read of SRAM can likewise
consume a pending store to the unselected range. DMA and programmed
words crossing the end of the chip remain outside this extension.

The normalized homebrew `ED` header with save nibble 5 selects a blank
1-Mibit FlashRAM in the direct and authenticated cold IPL3 profiles. The
[header convention](https://n64brew.dev/wiki/ROM_Header?oldid=5943) specifies
the save type. This header selects the byte-addressed Matsushita
board with manufacturer and device IDs `0032:00f1`. The explicit
`load_cartridge_test_program_with_flashram` entry imports caller-owned bytes
and overrides other save declarations. The explicit EEPROM and SRAM entries
can override this header too. `cartridge_flashram` exposes committed bytes.
The command register is at `0x08010000`. An accepted FlashRAM programmed
access advances PI_CART_ADDR after its two transferred halfwords when
the PI is idle. With PI DMA idle, aligned uncached words and the existing
PI byte and halfword load lanes use the selected array, ID, status or
page-buffer mode. The byte-addressed array wraps the second halfword to
the start of its 32 KiB burst region when a programmed read starts at the
last halfword, matching the pinned ares halfword path. PI_CART_ADDR still
advances past the two bus halfwords. The complete ID and status word must
fit within their covered first 64 KiB views.

In Matsushita Read Array mode, a complete programmed PI word starting at
`0x08020000–0x0ffffffc` reads zero when idle. A store here uses the same
Domain 2 latch and deadline as an empty save window. While pending it
blocks writes to the chip, including commands, and a save-window data
read can consume the latch early. A read beyond the array also consumes
an earlier ROM or IS-Viewer write. The out-of-array store leaves media
unchanged.
This follows [ares array indexing, data and writes](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/flash.cpp#L54-L157).
The [SDK chip spacing](https://github.com/decompals/ultralib/blob/e24c836796df4bf520ff8b11a5c9d2cea3a66cbd/src/flash/flashchange.c#L4-L7)
supports the 128 KiB boundary. Physical out-of-range data is unverified.
[SummerCart64](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_pi.sv#L174-L211)
selects no flash there, so its wiring can yield the open-bus pattern.
Neither result implies a present EverDrive at `0x0804002c`. Other modes,
Macronix and DMA retain their existing limits there.

On both chips, Read Array and Silicon ID modes also ignore a programmed
word that lies wholly in `0x08000000–0x0800ffff`, below the command
register. It uses the same Domain 2 latch, and a read after its release returns
the array or ID again. The same ares write path drops it. libdragon's SRAM
probe depends on this: on a FlashRAM board it stores a test pattern at
`0x08000000` and must not find it again. Array offsets from `0x10004` stay
outside the covered stores.

Flash DMA requires even lengths and follows the SRAM rules above for
unaligned RDRAM in both directions. A retail game reads a 128-byte page
back to RDRAM low bits `0b100`. Flash DMA can read the eight-byte ID at
`0x08000000` in a single PI page, read selected array bytes or write
within the 128-byte page buffer. An array read selects a 32 KiB region at the initial PI address and each new PI
page. Within a burst the chip wraps to the start of that region, as in
[N64brew Flash rev. 5773](https://n64brew.dev/wiki/Flash?oldid=5773)
and the pinned [ares PI DMA strobes](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pi/dma.cpp#L27-L45).
For Matsushita, PI pages of 32 KiB or less reselect at every wrap.
Larger pages can continue reading the same region across multiple RDRAM
buffer commits. The PI cursor advances linearly and the whole request
must fit in the 128 KiB aperture.

The [retail board table](../crates/pinch64-core/src/save_boards.rs) also
selects Macronix MX29L1100 (`00c2:001e`). On this chip each array address
strobe supplies a 16-bit **halfword index**. The PI cursor still advances
in bytes. For example, a read at offset `0x48c0` starts at byte `0x9180`.
Sequential data within one burst wraps in the same 32 KiB region as on
Matsushita. A new PI page doubles the new index again. Reject a transfer
before issue if any address strobe would exceed `0xffff`. ID reads, page
numbers, the command port and the save-file bytes keep their usual units.

The PI interrupt marks DMA completion. Resetting PI cancels its pending
buffers. A flash program or erase continues on its separate deadline.
Matsushita page-buffer writes clear bits. Macronix buffer writes replace
bytes. Programming either chip only clears bits in the selected page. Erase restores all bits in a selected 16-KiB sector or the complete chip.

On Matsushita, page program, sector erase and chip erase commit status and data after
28,125, 26,250,000 and 28,125,000 nominal guest ticks, respectively.
They use the approximate upper bounds from [N64brew Flash rev. 5773](https://n64brew.dev/wiki/Flash?oldid=5773).
The MX29L1100 uses that source's approximate 3.5 ms program and 85 ms
erase intervals (328,125 and 7,968,750 ticks at 93.75 MHz). Both success
bits start set on Macronix and stay set for the modeled successful operations.
Following the [pinned command and read behavior](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/flash.cpp),
Macronix enters explicit status mode after two consecutive D2 commands
and ID mode on one E1. Programming and erase enter status automatically.
The first status word retains the preceding read's final halfword in its
upper half (zero at power-on). The lower half reports current status.
These command quirks are comparator choices. N64brew notes that some
devices may require repeated ID commands too.

Until completion the status reports busy and the caller observes previously
committed bytes. Snapshots retain the pending operation, deadline and
page data. [Pinned ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/flash.cpp)
corroborates the selected ID, bit-clearing buffer and status fields while
applying array changes at issue. The reference publishes on completion.
PIO addresses outside the covered modes, other chip variants, chip
failure states and physical PI I/O timing remain open.

In the cartridge profile, uncached byte and halfword accesses to supported
MI, AI, PI, RI and SI register words use the on-chip RCP lane rules. A
load extracts its big-endian lane from an aligned word. A store shifts
the low 32 bits of the source into its lane and presents the resulting
full word to the device. An aligned uncached doubleword store delivers
its high word to the selected register. The adjacent register keeps its
state and a DMA port in the second word is left idle. Register validation,
side effects and nominal deadlines use the established word path. See the
[physical memory map](https://n64brew.dev/wiki/Memory_Map?oldid=5763#Physical_Memory_Map_accesses)
and [pinned ares RCP mapping](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/io.hpp).

#### MI and DPC

Aligned CPU word loads of MI_VERSION return the common console revision value
`0x02020102` at physical `0x04300004`. MI_INTERRUPT at `0x04300008`
reports the PI completion source in bit 4. MI_MASK at `0x0430000c`
has six source mask bits on read and six clear/set command pairs on write.
If both commands for a source are set, its enable command takes precedence
as in the pinned ares comparator. These registers use the 16-byte mirrors
through `0x043fffff`. The PI interrupt flag is visible in MI_INTERRUPT
while masked. When enabled it drives the RCP interrupt in COP0 Cause.IP2
at the next guest boundary. The same level feeds the CPU exception check
and Cause reads. A guest clears the PI source with PI_STATUS bit 1,
including while servicing the interrupt. The MI mask is initialized to
zero. The cartridge profile also connects SI. CPU stores to the read-only
MI_VERSION and MI_INTERRUPT registers complete without changing the
version, pending sources or mask. MI_MODE write bit 11 (ClearDP) acknowledges the DP source that
the RDP command interface below raises.
See [MI register definitions](https://n64brew.dev/wiki/MIPS_Interface?oldid=5753),
the [physical memory map](https://n64brew.dev/wiki/Memory_map?oldid=5763),
NEC U10504EJ7V0UM00 §6.3.6, and
[ares MI registers](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/mi/io.cpp).

MI_MODE exposes RepeatCount in bits 6:0 and the armed Repeat flag in
read bit 7. Write bits 7 and 8 clear and set the flag. Writing both or
neither changes nothing, and only a set takes the count. For an uncached CPU store to installed RDRAM, RepeatCount+1
counts bytes from the aligned doubleword base. The store's starting lane
masks the preceding bytes, and the burst wraps within the starting 2 KiB
row. An SD supplies the full eight-byte pattern. SW repeats its low word
in both halves, and SB and SH shift the full low GPR word into the
selected SysAD lane before duplication. Each covered store validates the
whole destination before writing and consumes Repeat on success, even if
all lanes are masked. Other MMIO, including PI domain register stores,
leaves Repeat armed.

A dirty data-cache line written back while Repeat is armed consumes it,
whether a miss or a CACHE operation evicts it. Its last doubleword repeats
from the line's address. SWL repeats its shifted word from the addressed
byte and SWR from the aligned word. SDL and SDR drive one word at a time
unless they store the whole doubleword. The first word repeats, then any
second word is written normally. A successful SC or SCD repeats like SW or
SD. A failed one leaves Repeat armed, as do uncached RAM loads, data-cache
fills and cache hits. A store to the read-only DeviceManufacturer or the
reserved registers after it consumes Repeat and changes nothing else.

These stop before any effect: a repeated store that reaches other RDRAM
registers, except the Delay broadcast; SC, SCD or a two-word SDL or SDR to
any RDRAM register; and an instruction fetch, fill or writeback through
RDRAM. The probes found fills inconsistent on hardware.
They also leave open whether DMA consumes Repeat. Pinch64 leaves it armed.
Loads other than LW follow LW by inference, and Create Dirty Exclusive
follows the measured evictions. MI Upper does not change a repeated
writeback, also by inference. A repeated writeback takes the time of an ordinary
one, which nothing measures. The store uses the existing guest instruction
boundary. EBus mode and physical burst timing remain open. See the
[Nemu Repeat probes](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/mi/repeat.rs),
[MI bus modes rev. 5753](https://n64brew.dev/wiki/MIPS_Interface?oldid=5753)
and the [pinned ares MI bus](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/mi/bus.hpp).

The cartridge profile connects the RDP command interface (DPC) at
`0x04100000`, with its eight registers mirrored every 0x20 bytes through
`0x041fffff`. DPC_START latches an 8-byte-aligned 24-bit address and sets
START_PENDING; a DPC_START written while START_PENDING is ignored. DPC_END
starts the pending transfer when none runs, even under FREEZE, marks
END_PENDING while one runs, and otherwise extends the last transfer.
DPC_CURRENT reaches DPC_END after a transfer's command intake (below). DPC_STATUS writes set or clear
XBUS, FREEZE and FLUSH. The [pinned nemu64-test RDP
cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rdp/mod.rs)
settle what the interface page leaves open: the ignored second START, END
under FREEZE clearing START_PENDING without setting END_PENDING, and the
status words of a started transfer and of one finished by SYNC_FULL. XBUS
selects SP DMEM, with wrapping offsets, instead of RDRAM; RDRAM reads use
the RI chip map. Command fetch runs to END in the register write that
allows it. Each framed command takes four guest CPU ticks to issue after
the preceding work finishes. PipeSync, SyncTile, triangles, rectangles and texture
uploads can add service. SYNC_FULL drains for 116 more ticks and raises
MI source 5 when that ends, never at the END store itself. Later commands
wait for the drain. PIPE_BUSY and START_GCLK span from the start of a
transfer, including an empty one, through SYNC_FULL completion.
CBUF_READY reads 1 when idle. As in ares, this extrapolates to the
power-on state because the pinned cases show the bit only from a
transfer's start on. TMEM_BUSY follows a window around each modeled 16-bit
upload, and DMA_BUSY, CBUF_READY and CMD_BUSY follow the intake and the
command times (below). The model does not resolve other individual
command stages.
FREEZE defers fetches for a started transfer or frozen extension until it
clears. It also holds command work scheduled before it set (see the
FREEZE hold below). PIPE_BUSY and START_GCLK during FREEZE extrapolate from the
unfrozen observations in the pinned cases. While FREEZE holds
unfetched commands, hardware may fetch ahead, and how far is unqualified.
Reads there, from the CPU and from RSP `$c10`/`$c11`, report this model,
which fetches nothing while frozen: DPC_CURRENT is the first unfetched
address, and DPC_STATUS reads FREEZE, the pending bits, and
PIPE_BUSY and START_GCLK as modeled (set from a transfer's start until
SYNC_FULL), with CMD_BUSY, DMA_BUSY and TMEM_BUSY set, and CBUF_READY
clear, only for work scheduled before the hold: DMA_BUSY and CBUF_READY
follow its intake, and CMD_BUSY and TMEM_BUSY follow the FREEZE hold
below. Accu64 #1144 reads CMD_BUSY set
(`062`, `0E2`) for a frozen END-only offer that hardware fetched while
frozen. The
[pinned ares RDP](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/rdp/io.cpp)
also fetches nothing while frozen and reports CURRENT unchanged and DMA_BUSY
and its buffer-busy bit clear. It sets PIPE_BUSY and START_GCLK only on
release. It agrees only because it also models no fetch-ahead; hardware may
advance CURRENT (the pinned nemu64-test notes up to 240 bytes) and show
different busy bits. Retail microcode polls both registers under FREEZE
(#449). While an END waits behind the held transfer, a fetch-ahead could
already have promoted it, so CURRENT and STATUS reads stop. For the same
reason a START
while an END waits behind the held transfer, an incremental END below the
held end, a lower END for the waiting transfer, and an XBUS change stop.
Guest stores and DMA writes into held command memory (RDRAM, or DMEM under
XBUS) are not checked: the later fetch sees them, although hardware may have
fetched earlier. FLUSH reads back as status bit 2. What it does is
unqualified, so it may be set or kept only while the DPC is idle (no START
latched, no transfer or command unfinished, PIPE_BUSY clear), and a START or
END write while it is set stops. The guest stops before effects on a write
to DPC_CURRENT or a busy counter, a simultaneous set and clear, an END below
CURRENT for an incremental transfer or below START for a new one, a
transfer reaching outside the available memory, and byte, halfword,
doubleword or unaligned accesses to the DPC window.

DPC_CLOCK reads the low 24 bits of a nominal 62.5 MHz RCP clock, sampled
at the shared 2:3 RCP-to-CPU phase. It advances during FREEZE. DPC_STATUS
bit 9 sets its origin to the current sampled clock. The CPU samples before
retiring its access, and the RSP samples the current shared guest time.
DPC_PIPE_BUSY counts nominal RCP cycles with the modeled PIPE_BUSY status
set, up to SYNC_FULL. Its clear at status bit 7 zeros the accumulated count
while keeping the active interval. DPC_TMEM counts nominal RCP cycles with
TMEM_BUSY set, and status bit 6 restarts it from zero, also inside a busy
window. DPC_CMD_BUSY reads zero: no counter evidence fixes it against the
modeled CMD_BUSY interval, and its status clear leaves it at zero.
The RSP reads these same counters through COP0 registers 13–15 at the
shared guest time. CPU word stores to DPC_CLOCK retire without changing
the clock origin or starting a transfer. The pinned
[read-only clock probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp_timing/mod.rs#L90-L118)
writes an earlier value and accepts a 24-bit clock delta from 0 to 100.
It uses the CPU bus. RSP COP0 writes to CLOCK remain unsupported.
Counter state survives restore and depends only on guest time.
Memory contention other than below, depth-dependent raster timing and counter accuracy
during unqualified fetch progress remain outside this model. See [RDP interface rev. 5765](https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765).

##### Texture uploads and completion

On an 8-, 16- or 32-bit Set Texture Image,
LoadBlock and LoadTile add guest CPU clocks after their own command time, and
so does LoadTLUT on a 16-bit one. The CPU samples before retirement, the RSP at
its shared tick. LoadBlock has one row of integral S coordinates. LoadTile uses
the integral parts of the S and T endpoints. Each span is inclusive. Skip the timing estimate for reversed
extents, transfers larger than TMEM after row padding and 4-bit images.
Command framing, renderer work and memory effects still apply.

For a row of `w` doublewords (its texels' bytes, rounded up) and `h`
rows, use `32 + 5*w*h + 9*(h-1) + 27*extra` ticks. Here `extra` counts the
additional 64-byte blocks when each row starts a separate transfer,
`h*ceil(w/8) - ceil(w*h/8)`. This estimates the incremental time to raw
MI.DP over a matched no-load list.

- [Accu64 #1128](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md#nonzero-dxt-texture-load-timing)
  measured 16 RGBA16 LoadBlocks at 128 and 2048 bytes. The contrast gives
  about five CPU clocks per doubleword. At that rate the joint intervals
  allow 11–20 whole Count per upload for setup. Use the rounded midpoint
  of 16 Count. The [aligned 4 KiB holdout](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md#width-one-4-kib-loadblock-holdout)
  tests the longer transfer independently. The raw-DP load-minus-NoOp
  contrast fits at 2 and 4 KiB, and so does DPC_TMEM at 4 KiB. At 2 KiB,
  DPC_TMEM reads 32 clocks low. The full holdout list leaves two
  residuals:
  - Raw DP comes at least 168 Count (2 KiB) and 114 Count (4 KiB) early.
    That is consistent with the unmodeled LoadSync service.
  - Terminal CURRENT comes at least 3,836 and 7,577 Count late. The
    second fetch waits for the command holding the last buffered
    doubleword, which is during the 14th upload. The console's CURRENT
    reaches END during the eighth upload.

  The test is `dp::texture`'s
  `the_4_kib_holdout_checks_upload_cost_and_records_refill_residuals`.
- [Programming Manual §13.9](https://ultra64.ca/files/documentation/online-manuals/man/pro-man/pro13/13-09.html)
  describes row padding and separate transfers. The [N64Research hardware runs](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/1_parallel_fix/4_rdp_timing_v3/hardware/rdp_timing_005.txt#L406-L413)
  give a median 1,108 and 1,107 extra Count for eight 32×32 and 64×32 tiles
  over equal blocks with VI off, about nine ticks per extra row. At 8×8,
  900 extra Count gives 225 ticks per upload. After seven extra rows,
  the six additional 64-byte transfers account for 27 ticks each. The
  [N64Research model](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/0002-n64-model-RDP-execution-time-so-frame-pacing-matches.patch#L1258-L1275)
  also accounts for 64-byte blocks. Pinch64 uses a nominal aligned cost.
  Actual address alignment, source stride, page crossings, concurrent
  traffic and format-specific anomalies remain unqualified.
- The same runs show that only bytes and rows count, not the texel size.
  RGBA32 and CI8 tiles (cases 398–401) fit the formula within 2%. With 512
  loads each, [v34b](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v34b_ntsc_001.txt),
  [v34c](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v34c_ntsc_001.txt)
  and [v34d](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v34d_ntsc_001.txt)
  time 2 KiB as I8, CI8 and RGBA16 tiles, and as CI8, RGBA32 and RGBA16
  blocks, within 0.1% of each other. A load declared 4-bit stopped the
  console there, though Accu64 #1410 completes 4×4 ones, so it takes only
  its issue time.
- While the picture is scanned out, cases 398–400 take 7–11 ticks more per
  load and case 401 (512 doublewords) 43. The model adds nothing to 8- and
  32-bit loads. The same table shows less for repeated 16-bit loads than the
  scanout cost below: 11 and 50 ticks per LoadBlock of 256 and 512
  doublewords, 23 and 50 per LoadTile, where the model adds 175 and 399.

A LoadTLUT of `n` entries in one row takes `77 + 13*n/8` ticks, rounded up.
Cases 402 and 403 (16 and 256 entries) and v34d give the slope. [Accu64 #1119
and #1120](https://github.com/rcombs/Accu64/blob/d5bf30a7/docs/qualification/rdp-texture.md#forward-and-reversed-s-multi-row-loadtlut)
raise raw MI.DP 158–184 Count after END for a list with one 33-entry load,
which leaves 51–103 ticks for the fixed part. Its midpoint also reproduces the
whole lists of cases 402 and 403, so it may hold part of the unmodeled
LoadSync time. In v34d each load, with a LoadSync before it and a PipeSync and
SyncTile after it, takes 6 or 7 ticks less than the model. Visible scanout does
not lengthen cases 402 and 403. A load of 45 rows stopped the console, and with S
reversed it loaded nothing but took roughly 600 ticks (#1119, #1120). Both
kinds keep their issue time, as do images of other sizes and more than 256
entries.

The command time and drain come from [Accu64
8dd51ed](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md).
LBI1 and LIA1 lists hold 128 commands: Set Texture Image, LoadSync, one
upload, NoOps and a final SyncFull. With scanout closed, raw MI.DP follows
END by 1,252–1,357 Count for a 3,200-byte RGBA16 LoadBlock, 867–972 for
2,048 bytes, 579–684 for a 1,024-byte IA16 block and 964–1,069 for a
2,048-byte IA16 block. Less the upload estimate above, all four leave
616–632 ticks for the commands and the drain. With VI stopped, SFR1 raises
raw MI.DP 54–76 Count after END for a bare FullSync and for NoOp, NoOp,
FullSync, and RFO1 57–80 Count for a FullSync from a CPU END. At four ticks
per command these bound the drain to 110–120 ticks. Solved jointly, the
brackets allow 3.71–4.08 ticks per command, so four is the only whole value.
Pinch64 uses a 58-Count drain. In LBI1 the no-upload LBC1 and LBL1 masks
refill past 240 bytes at 58–98 Count, as 30 commands at four ticks would;
LBC1's upload-minus-mask brackets check the upload estimate only. While
the VI scans a picture line at the write, a 16-bit upload takes 7/8 tick
more for each doubleword past the first 56. Accu64's visible-minus-closed
DPC_TMEM contrasts for lone loads bound this: LBL1 +190–202 RCP clocks for
3,200 bytes and +106–118 for 2,048, inside LBC1's +178–206 and +92–138,
with LPO1's 2,048-byte grade bands at 800–860 closed and 900–1,024
visible, and LIA1's visible 1,024-byte TMEM_BUSY clear at +418–497 Count.
Thresholds of 53–60 fit; the DPC_TMEM fit uses contrasts only, and the
model's absolute values sit 13–45 above LBC1's. The command intake and NoOp
tail take no contention, so in the visible LBI1 and LIA1 arms the refill
reads up to 21 Count early, terminal CURRENT 5 and raw MI.DP 4. Repeated
loads take less: visible scanout adds +1,068–1,660 DPC_TMEM to MTV2's and
MTE1's lists of 16 2 KiB loads where the model adds 1,867; no per-upload cost
fits both. MTV2 adds 546–1,316 more when the scan plane shares the
texture's 1 MiB group, which the model ignores. Each upload takes the line
state at the write and is not split when it starts later or crosses into
or out of the picture. Other VI widths and formats, interlace, PAL and most
IA16 loads take the same cost without evidence. Not modeled: the
further delay SFR1 shows after LoadSync; TMS1's 512-byte arm,
6–28 Count later than the model; and the much larger shortfall
of #1408's lists of 16 LoadSyncs.

TMEM_BUSY is set from 150 ticks after a modeled 16-bit upload's service
begins until 89 ticks after it ends. TMS1 (LoadSync, LoadBlock, FullSync)
raises it 77–109 Count after END and clears it 95–133 Count (128 bytes)
and 208–241 Count (512 bytes) after END; a NoOp leaves it clear and
DPC_TMEM unchanged. In LBI1 and LIA1 it is clear at +64 (set at +96 in
LBI1),
rises 66–130 Count after END and falls 978–1,072, 651–752, 386–433 and
484–737 Count after END. Against the upload estimate these brackets allow
a 150–176-tick rise delay and an 84–96-tick fall delay. TMS1's counter
cuts (19 at +92–93 Count, 161 at the 512-byte +197–198 cut; the model reads
17–19 and 157–159) hold the rise near 150, and the settled increments (34
or 36 for 128 bytes, 190 or 192 for 512) place the fall 61 ticks before the
rise plus the service. The estimate's five ticks per doubleword leaves the
512-byte count 2–4 RCP cycles high. Visible scanout lengthens the service
as above, and the window with it. Not modeled: the
source page phase (LIA1's +160 cut reads 109–112 for 1,024 bytes and 89–90
for 2,048, the model 103 for both); back-to-back 2 KiB uploads, which read
the bit clear 989–1,005 Count after the second END while the model falls
at +1,041. Accu64 #1405's lone 512-byte load reads the bit clear
(`0A0`) before the +96 arm's append. Pinch64 sets it at +122.5 Count.
The exact read time is unqualified. Loads from 8- and 32-bit images and
palettes set no TMEM_BUSY, though the console does. N64Research's cases 398–403
count within 8% of what this window would give, except 16 RCP clocks against 28
for 16 palette entries and 128 against about 880 for a CI8 32×32 tile. A FREEZE
inside a window stalls the DPC for good, which was measured for one 16-bit
LoadBlock only, so here it pauses these loads. Rows under 64 bytes count one
clock per doubleword, and 16-bit tiles share that: 8×8 counts 16 against the
model's 184 and 16×16 64 against 428 (cases 390 and 391).

##### FREEZE hold

Accu64 TFR1 (VI stopped, SP halted, a primed 512-byte
RGBA16 LoadBlock or a NoOp between LoadSync and FullSync, FREEZE at +48
or +136 Count after END and cleared at +432) settles what FREEZE does to
work already scheduled. Set early, before TMEM_BUSY rises, it keeps
TMEM_BUSY clear, DPC_TMEM unchanged and raw MI.DP clear through the hold;
TMEM_BUSY is set 64 Count after the thaw. In the calibration runs raw
MI.DP rose 142–166 Count after the thaw (10–34 for the NoOp list); the
score itself only requires it after the thaw. Set while TMEM_BUSY reads set,
it stalls the upload for good: FROZEN and TMEM_BUSY stay set, DPC_TMEM
gains 210 RCP clocks between cuts about 157 Count apart, and after the
thaw STATUS reads `0x0F0`, CURRENT is at END and raw MI.DP stays clear
past +32,768 Count. Pinch64 holds outstanding work at the FREEZE write,
except that a 16-bit upload whose service began runs on to just before its
TMEM_BUSY rise, a choice fitted to the 142–166 calibration (a hold at the
write gives 192); on the thaw every later edge moves by the hold, and a
thaw that would move one past guest time stops. Intakes already
scheduled (CURRENT, DMA_BUSY, CBUF_READY) are not held; the next fetch
group's start waits for the held commands. CMD_BUSY, TMEM_BUSY, DPC_TMEM and
the SyncFull edges read as of the hold point. FREEZE
set while the modeled TMEM_BUSY is set stalls the DPC: that window and
any open CMD_BUSY interval never end, PIPE_BUSY stays set with
START_GCLK clear, no later work runs or raises MI.DP, and a later START
or END stops. The hold point of PipeSync, SyncTile, fill and drain service other
than TFR1's NoOp drain, of palette, 8-bit and 32-bit loads (which stand still
at the write), and FREEZE in an upload window's fall delay are extrapolated. The model's LoadSync list drains early (above), so an
early FREEZE written 55 Count or more after END, still inside TFR1's
24-Count write aperture, falls outside the NoOp calibration, and from
+64 finds the list already finished. START_GCLK during a stall's hold is
extrapolated from the post-thaw `0x0F0`. See `crates/pinch64-core/src/dp/freeze.rs`. Loads whose
modeled service is 61 ticks or less (a LoadBlock of 40 bytes or less) get
no window. A status
bit 6 clear inside a window restarts the count there, extrapolated from
the pipe counter.

##### Fill-cycle rectangles and pipeline syncs

A PipeSync occupies 75 CPU ticks
including issue. On both RDRAM and XBUS the
[NTSC measurements](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/1_parallel_fix/4_rdp_timing_v3/hardware/rdp_timing_005.txt#L420-L434)
give 12,800 extra BUFBUSY clocks for 256 PipeSyncs. At the nominal
3:2 clock ratio this predicts +284 Count for eight PipeSyncs replacing
NoOps. All six stopped [FPS1 contrasts](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/graphics-scheduling.md#rgba16-fill-pipesync-overlap)
include that value, even with no draws. SFR1's PipeSync, NoOp, SyncFull
takes 99.5 Count here and 92–114 on hardware.

A SyncTile occupies 50 CPU ticks including issue, from case 406 of the same
file: 8,448 extra clocks for 256 of them. After texture loads, N64Research
v34b and v34d measure 46 ticks. Both syncs have a flat cost, but the console
absorbs much of it after blended depth draws. With its SetTile, a SyncTile adds
33–37 clocks after write-only rectangles of up to 320x8 and 5–29 after blended
depth ones ([r6_b](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/r6_b.txt)),
where this model charges 36. A SetTile, SetTileSize and SyncTile before each
blended depth triangle add −6 to +9 clocks
([v24](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v24_ntsc_002.txt)),
where it charges 39, and a PipeSync adds 4 to 21, where it charges 50. Those
triangles take 710–1,350 clocks each.

A LoadSync takes 25 clocks alone (case 407), but only its issue time here. The
upload cost was fitted to lists with a LoadSync before each load and holds part
of it, so charging both would make those loads too long.

Estimate the service of whole-pixel RGBA16 and RGBA32 fills without
interlace, depth access or image reads, using the state at the command.
Intersect the [inclusive rectangle](https://ultra64.ca/files/documentation/online-manuals/man/n64man/gdp/gDPFillRectangle.html)
with the [exclusive scissor limit](https://ultra64.ca/files/documentation/online-manuals/man/n64man/gdp/gDPSetScissor.html).
Empty or reversed spans and fills outside these conditions retain only
issue time. This changes completion and work queued behind the command.
The renderer still receives the original list and publishes at the
submitting write.

- The [peak fill rate](https://ultra64.ca/files/documentation/online-manuals/man/n64man/gdp/gDPSetCycleType.html)
  is one doubleword per RCP clock. For an unloaded 320×240 RGBA16
  rectangle [FEG1](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/graphics-scheduling.md#rgba16-fill-geometry-and-render-stride)
  gives 265,576–265,604 Count from END to raw MI.DP for eight draws
  with VI stopped. From the midpoint remove nine PipeSyncs, twelve
  other issues and the 116-tick drain. That gives 66,293 ticks per
  rectangle including issue, rounded to the nearest tick.
- Each row takes 1.5 ticks per doubleword touched plus
  `66293/2400 - 12` per 64-byte block. The clear above spans 2,400
  blocks of eight words. Respect the color address, stride and
  clipped origin, as block alignment matters for narrow writes
  ([prior model](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/0002-n64-model-RDP-execution-time-so-frame-pacing-matches.patch#L1300-L1314),
  [wide-span measurements](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v44_ntsc_001.txt)).
  Between rows add ten ticks per 2 KiB skipped, in proportion to
  bytes up to one page. FEG1's 64×64 stride change from 64 to
  320 skips 512 bytes per gap, 126 pages in eight draws. The measured
  584–662 Count difference gives 9.27–10.51 CPU ticks per page.
- Short rows have a floor of 20 ticks (16-bit) or 22 (32-bit),
  plus 2.5 per further doubleword in the first block and the block
  cost for each additional block. [Cases 3, 7 and 14](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/1_parallel_fix/4_rdp_timing_v3/hardware/rdp_timing_005.txt#L16-L31)
  give about 37.8 ticks per 32-pixel RGBA16 row and 19.6 and 22.4
  per one-pixel row after subtracting the empty-list median.
  Accumulate fractions and round once per rectangle.

These estimates do not model bank or page state, overlap or timing
differences within the accepted fill modes.
[FMS1](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/graphics-scheduling.md#rgba16-fill-mode-and-scissor)
has scissor and additivity contrasts consistent with zero at closed
scanout, but changing OtherModes adds 58–136 Count to the train and
visible scanout costs about 10,000 more. The first delay is not included.

##### Triangles and other rectangles

Outside fill cycle, a triangle or
rectangle adds a fixed cost per line drawn and a cost per pixel. The pair
depends on the cycle type, a 32-bit color image, depth compare or update,
and image read, all taken from the state at the command.

- Each pair is the least squared relative error fit to the
  [`rect` and `copy` cases](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/1_parallel_fix/4_rdp_timing_v3/hardware/rdp_timing_005.txt)
  8 to 320 pixels wide that pass any depth test, NTSC with VI off, less
  the empty list and four ticks of issue. One- and two-cycle rates stay
  within 12% of every such case, copy within 18%. The one-pixel-wide
  cases do not follow the line: the model gives 46% less to 27% more.
- Shade, texture and filter commands add under 3% there. The triangle
  cases were not fitted. Opaque ones are within 16%.
- Those rectangles lie on top of each other. Triangles spread over the
  picture cost more for each line with pixels when they read the image or
  use depth. In 16-bit modes such a line adds these RCP clocks. 32-bit
  color was not measured and adds none.

  | Cycle type | Image read | Depth | Both, compare alone | Both, with update |
  | --- | ---: | ---: | ---: | ---: |
  | One | 12 | 12 | 6 | 6 |
  | Two | 12 | 8 | 0 | 8 |

- They are chosen for N64Research's console times of game triangles in their
  own lists, VI off. Each time below is a difference to a list with No_Ops
  in the triangles' place, whose 2.67 clocks each are added back. The ratios
  are these rates to the console, with lines and pixels of the game triangles
  as the study's emulator logged them. It takes the widths as this model does
  but counts at least one pixel a line, so the model itself is a few points
  lower. The v89 rows are net of the No_Ops, which changes them by about 0.01:

  | Triangles | Without the extra | With it |
  | --- | ---: | ---: |
  | 89 groups of 16, two cycles ([v89](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v89_ntsc_001.txt)) | 0.95 | 1.01 |
  | Those groups with at most 8 lines on average | 0.92 | 1.01 |
  | One frame, one cycle ([v107](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v107_ntsc_001.txt)): image read | 0.81 | 0.97 |
  | The same frame: depth | 0.76 | 0.96 |
  | The same frame: both | 0.92 | 1.00 |
  | Strips 1 to 8 pixels wide (v107): image read | 0.65–0.75 | 0.86–0.95 |
  | The same strips: depth | 0.64–0.74 | 0.82–0.89 |
  | The same strips: both | 0.83–0.92 | 0.91–0.99 |

  The 53 groups of v89 that mostly pass the depth test go from 0.91 to 0.96
  and the 20 that mostly fail it from 1.07 to 1.15. Single groups range from
  0.70 to 1.63. The extras of 8 and 0 clocks for both favor triangles that
  pass: a least squares fit over all the v51 parts below, failing ones
  included, gives about 0 to -2 and -6 to -7.
  Two cycles with image read alone have only triangles of three lines
  ([v22](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v22_ntsc_002.txt)), now 0.89 to 0.98. Opaque triangles in one cycle get no extra
  and stay at 0.86 in that frame and 0.73 to 0.89 as strips.
- The console also takes a fixed time for each triangle in the strips, but
  adding one makes the smallest game triangles too long.
- Seven of the eight frames of one game were checked whole, VI off
  ([v22](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v22_ntsc_002.txt)). Their
  triangles, all in two cycles, take 0.94 to 1.04 of the console's time, net
  of the No_Ops, and took 0.89 to 0.98 with widths from the middle of the
  line and extras of 6 for depth and 4 for both. Three of the frames were also
  measured a twelfth of the triangles at a time
  ([v51](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v51_ntsc_001.txt)),
  which helped choose the extras. Of the 36 parts 22 are within 10%. The rest
  go from 0.76 to 1.44. Those over 1.10 are mostly small triangles, or have
  many that fail the depth test. All of these are without the hidden parts
  below. With them, two of the frames go from 1.00 and 0.99 to 1.02 and 1.03,
  and of the 24 parts of two frames 18 are within 10%, not 16. The lowest, a
  part with large triangles that reach outside the screen, goes from 0.76 to
  0.92.
- Single triangles at random places cost more than those of games. Blended
  depth triangles up to 8 pixels wide that pass (v22) take 0.68 to 0.92 of
  the console's time at 2 to 16 lines and 0.57 to 0.64 at one line. Upright,
  slanted and pointed ones 4 and 12 pixels wide
  ([v23](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v23_ntsc_002.txt)) take 0.88 to 0.95. Those 24 to 64
  pixels wide in v22 are at 0.78 to 1.25. With depth alone, v22's triangles up
  to 8 pixels wide take 0.72 to 0.83 at three lines.
- Triangles that pass a depth test on top of each other are up to 21% too
  long in the `tri` cases and up to 55% in v23.
- Accu64 [#1131](https://github.com/rcombs/Accu64/blob/101949cebe2a980e9622cfc3bdb0ecc208d58188/docs/qualification/rdp-raster.md#repeated-opaque-triangles)
  and [#1132](https://github.com/rcombs/Accu64/blob/101949cebe2a980e9622cfc3bdb0ecc208d58188/docs/qualification/rdp-raster.md#framebuffer-reads-and-z-traffic)
  are a second source of blended depth triangles. The model gives 20%
  less than the console for their 16-line minus 4-line contrast. For #1132's
  image read with depth on, it gives 33% less at 16 lines and 31% less at 4.
  Their color and depth images share a megabyte, which v24 also finds slower.
  Their own placements differ by about 11%.
- Lines and widths drawn are clipped to the scissor, including its interlace
  field. The RDP walks a triangle's edges on each quarter line and draws from
  the leftmost to the rightmost place they reach in the line. A slope of
  eight pixels a line makes a line six pixels wider in the model. At the
  model's cost per pixel, the console charges it as four to five in N64Research's
  [v36](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v36_ntsc_001.txt).
  A line whose edges coincide costs the
  fixed part. In raw MI.DP that is within 5% with depth compare, and about
  9% too much without it in
  [pilot values](https://github.com/rcombs/Accu64/blob/101949cebe2a980e9622cfc3bdb0ecc208d58188/src/rdp/rdp_zero_width.inc),
  of Accu64's
  [zero-width edges](https://github.com/rcombs/Accu64/blob/101949cebe2a980e9622cfc3bdb0ecc208d58188/docs/qualification/rdp-raster.md#zero-width-edge-service-by-height).
- What the scissor hides of a triangle takes time too. N64Research timed it
  with the VI off, in RCP clocks:

  | Hidden part | Console | Pinch64 |
  | --- | ---: | ---: |
  | Each pixel between the major edge and the scissor, one cycle and two ([v47](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v47_ntsc_001.txt), [v48](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v48_ntsc_001.txt)) | 1.0 and 2.0 | 1 and 2 |
  | Saved on such a line, against lines with nothing hidden: opaque in one cycle, image read in one, depth too in two | -2 to 17, 14 to 47, 1 to 69 | 0, 15, 42 |
  | Pixels beyond the scissor's other side | 0 | 0 |
  | A line wholly beside the scissor, at any width (v48) | 10.95 to 11.12 | 11 |
  | Each line above the scissor ([v50](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v50_ntsc_001.txt)) | 9.0 | 9 |
  | Saved by the first line drawn after those, for 8 lines inside, against none above: opaque, image read, depth too | 6 to 9, 42 to 64, 8 to 71 | 7, 36, 45 |
  | Lines below it | 0 | 0 |

  What is saved depends on where the triangle lies. The values are those of the
  study's model. Depth without image read was not measured, nor were copy cycle,
  charged half a clock for each pixel as in that model, and interlaced scissors. There the lines above
  count for both fields. Large triangles of a background or a sky often reach far
  outside the screen. In one frame of
  [#2364](https://github.com/boburning/pinch64/issues/2364) the hidden parts take
  an eighth of all command work.
- The hidden part uses no RDRAM and takes no longer here while the VI reads a
  picture. In anti-aliasing modes 0, 1 and 3 the study's model does the same. In
  mode 2 it slows the whole list by about 3%, the hidden part too. That was not
  measured apart. What other RDRAM traffic takes from the RDP is charged the same
  in the hidden part as in the rest.
- A line starts where the major edge is farthest out on its four quarter lines,
  also on the first and last line of a triangle, which may have fewer. So steep
  small triangles on the screen take a few clocks more too.
- The RDP counts a line's pixels from the major edge in 12 bits. Where the edges
  cross just outside the scissor, a line can end behind its start, and the RDP
  walks 4,096 pixels without drawing one. The study's
  [report](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/REPORT_en.md)
  finds 9 such lines among 1,634 game triangles in
  [task_timing v48](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v48_ntsc_001.txt).
  In two cycles each takes 8,106 to 8,289 clocks more than its model without
  them. The model here takes about 8,200.

Without the pixels, the model cannot tell which depth tests fail and charges
each as a pass. Of the modeled time, the cases that fail all of them mostly
take 0.46 to 0.7 on hardware, and up to 0.86 in two cycles at 16 bits. Small
blended triangles that fail are charged up to 38% too much at 3 to 8 lines
(v22, v24). Scenes with much hidden overdraw are charged too much.
Update-only depth is charged as compare and update. That is 15 to 17% too
much for small triangles in v24. In one cycle, for rectangles and without
image read, compare-only depth is too. 4- and 8-bit color images are charged as
16-bit. Lines whose edges cross by a quarter pixel or more on all their quarter
lines are charged nothing, which was not measured. A triangle wholly below
the scissor takes 67 to 76 clocks in v50 and is charged nothing. In fill cycle,
triangles and texture rectangles still take only issue time. What the
picture and other RDRAM traffic take is added separately (below).

##### Drawing while a picture is shown

Fills, copies, triangles and other
rectangles take longer while the VI reads a picture from RDRAM. The costs
above are for the VI off. A draw that starts on a line of the picture takes
these 64ths more:

| VI_CTRL anti-aliasing mode | 640 bytes shown per line | 1,280 bytes | Console, VI on over VI off |
| --- | ---: | ---: | --- |
| 0 or 1 | 8 | 24 | 1.10 to 1.14 at 640, skies apart ([v88](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v88_ntsc_001.txt)), 1.32 to 1.34 at 1,280 ([v15](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v15_ntsc_001.txt)) |
| 2, resampling only | 2 | 2 | 1.02 to 1.04 at 1,280 ([v45](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v45_ntsc_001.txt)) |
| 3, replicated | 0 | 2 | 1.003 to 1.007 at 640 ([v43](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v43_ntsc_001.txt)), 1.034 to 1.038 at 1,280 (v15) |

- Between the two widths the share grows evenly in whole 64ths, which is
  assumed. Below and above them it stays the same.
- Where the share is not 0, it takes 2 more when the picture starts in the
  megabyte that is drawn to. In v45 that costs 1 to 5%.
- The v88 rows are parts of four lists of one game and lie mostly inside a
  picture. The v15 lists also run through the vertical blanking, where
  traces of [task_timing v26](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v26_ntsc_001.txt) show almost no loss.
- [FEP1](https://github.com/rcombs/Accu64/blob/d5bf30a7/docs/qualification/graphics-scheduling.md#matched-rgba16-fill-pacing-across-scanout-modes),
  not used for the shares, has eight fills inside a picture. They take 17.1%
  longer than with the pixel type off, and 15.6% here.
- Two-cycle triangles without depth, such as a sky, take 25/64 of the share in
  modes 0 and 1. In v88 the 25 of one list lose 5.2% on the console (69,468 and
  73,060 ticks), and 5 to 6% here inside a picture. The study's [section on
  v92](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/REPORT_en.md)
  takes the same share. Sixteen of the 25 are large and opaque and take nearly
  all of that time, so the number says little about small or blended ones. Mode
  1, wider pictures and 32-bit color take the same part without a measurement.
  In one cycle, small triangles without depth lose 5 to 16% in v45, so they keep
  the whole share. So do rectangles that read the image without depth: the study
  gives them 0.37 of it, but charges the loads between them more than is done
  here.
- Otherwise the kind of draw matters on the console and not here. In v45, with
  mode 0 at 640 bytes, one-cycle triangles with opaque texture and fills take 15%
  longer in a color image 320 pixels wide and 5% in one 640 wide. Blended
  one-cycle triangles and two-cycle ones with depth take 9 to 11%.
  Draws that fail the depth test lose about a third of what passing ones do
  (`rdp_timing_005`, mode 2).
- `rdp_timing_005` also has mode 2 at 640 bytes inside a picture. Most
  passing draws take 5 to 7% longer there, against 3 or 6% here.
- The other commands of a list lose time too: 12 to 14% in v88's rows
  without draws. Only 16-bit uploads have such a cost here (above), so a
  whole list still gains less than on a console. About 4% more is lost when
  the picture lies in the depth buffer's megabyte, which is not included.
- The registers and the current line at the DPC write give the pictures for
  all the work it starts, also in later fields. A later change of the VI
  registers, a leap line of another length, or work held by FREEZE does not
  move them.
- A 32-bit picture counts by its bytes, which was not measured. PAL takes the
  same shares, but its console loses more: 1.18 against 1.12 in mode 0 at 640
  bytes ([v15b](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v15b_pal_001.txt)) and about 1.15
  against 1.04 in mode 2 at 1,280 bytes.

##### Memory traffic beside the RDP

A cache line transfer that starts, or an RSP
DMA that is requested, while command work is outstanding makes that work end
later. The costs are averages over whole game lists on an NTSC console with the
VI off, in RCP clocks for each transfer:

| Transfer | Pinch64 | Console, [v42](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v42_ntsc_001.txt), ten lists | Console, [v56](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v56_ntsc_001.txt), four lists |
| --- | ---: | ---: | ---: |
| Data cache fill | 10.7 | 8.5 to 11.8, mean 10.4 | 8.4 to 11.5, mean 10.2 |
| Instruction cache fill | 6.7 | 5.1 to 8.0, mean 6.4 | 5.5 to 7.1, mean 6.3 |
| Data cache fill and writeback | 14.0 | 12.1 to 15.0, mean 13.8 | 11.9 to 14.4, mean 13.5 |
| RSP DMA, 64 bytes | 10.7 | 8.1 to 10.4 | |
| RSP DMA, 168 bytes | 25.3 | | 25.6 to 30.3, mean 27.9 |
| RSP DMA, 344 bytes | 49.3 | | 44.7 to 50.5, mean 47.2 |
| RSP DMA, 512 bytes | 72.7 | 69.0 to 73.7 | |

The costs were chosen from v42, with a line chosen for its DMA lengths.
That line gives 25.3, 49.3 and 144.0 for the lengths in
[v57](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v57_ntsc_001.txt):
26 to 34 on the console for 168 bytes, 45 to 53 for 344 and 145 to 155 for
1,024, by list and place in RDRAM. v56 repeats four of the same lists on
another run. A real task that was not used, frame 2316 in the study's [section
on
v20b](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/REPORT_en.md),
loses 0.057 of a field to its 1,164 RSP DMAs of 262 bytes on average with the
VI off, and 0.080 with it on. These costs give 0.043 and, with the picture's
part below, 0.053.

- An Index or Hit Writeback D costs what a writeback with a fill adds.
- The cost is a debt until guest time reaches the next SyncFull or a DPC write
  arrives. Then the later edges move by it. Until then STATUS, DPC_TMEM and
  DPC_CURRENT follow the old schedule. DPC_CURRENT, DMA_BUSY and CBUF_READY
  move only at a DPC write, so nothing the CPU does without one changes what an
  RSP lead reads.
- Work that FREEZE holds and idle time take no cost.
- While the VI reads the picture, a cache fill or writeback costs 22/64 more in
  VI anti-aliasing modes 0 and 1 and 9/64 more in mode 2, and an RSP DMA 16/64
  and 6/64 more, in whole CPU ticks. In v56, over lists that also run through
  the blanking, data fills and writebacks cost 1.27 to 1.36 times as much in
  modes 0 and 1 and 1.10 to 1.16 times in mode 2, and RSP DMA 1.19 to 1.28 and
  1.07 to 1.14 times. Instruction fills cost 1.33 to 1.38 and 1.10 to 1.14
  times in
  [v59](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v59_ntsc_001.txt).
  The pictures are those of the last DPC write that brought commands, as for
  drawing (above).
- A transfer takes less from a plain triangle: two cycles, without image read or
  depth, as a sky often is. A cache fill or writeback then costs 15/64 of the
  above, or 22/64 while the VI reads the picture, and an RSP DMA 35/64 or 48/64.
  The shares are those of the study ([CPU](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/0073-n64-rdp-a-CPU-cache-line-transfer-costs-the-RDP-less.patch),
  [RSP](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/0072-n64-rdp-an-SP-DMA-costs-the-RDP-less-beside-a-write-.patch)),
  which gives these RCP clocks beside the 25 triangles without depth of a game
  list, 16 of them large and plain. The two data fills are to the DRAM row used
  last and to another:

  | Transfer | Pinch64, VI off | Console, VI off | Pinch64, picture read | Console, picture read |
  | --- | ---: | ---: | ---: | ---: |
  | Data cache fill | 2.7 | 1.1, 2.3 | 5.3 | 2.6, 4.7 |
  | Instruction cache fill | 1.3 | 1.1 | 2.7 | 2.1 |
  | Data cache fill and writeback | 3.3 | 4.0 | 6.7 | 8.4 |

  An RSP DMA costs the console 19 and 33 there, 0.52 and 0.75 of what the study's
  model took before (0.55 and 0.75 here). The picture was read in anti-aliasing mode 0
  and the shares apply in every mode. Other kinds of command take the full
  cost, though beside loads and state commands a console loses less too.
- Against a [console
  log](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/bar_tasklog_hw_005_normal_frames.txt)
  of a game's intro that gives no number here, matched frame by frame, drawing
  ends 2 to 9% too early in means of 20 frames over the first 160. Without the
  picture's part it was 7 to 15%. Both were with triangle widths from the
  middle of the line, the earlier extras and the whole share for skies. With the widths and extras above, five of those lists
  alone with the VI off end between 3% too early and 3% too late in
  [rdp_timing v22](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/v22_ntsc_002.txt).
  Texture loads agree within 1% and fills within 2%.
- The CPU waits too. A demand fill of a cache line that starts beside command
  work takes 5 CPU cycles longer, or 6 while the VI reads the picture.
  [task_timing v96](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v96_ntsc_001.txt)
  times fills at uneven intervals beside two game lists. The study's
  [report](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/REPORT_en.md)
  puts the average wait of a data and an instruction fill at 4.8 and 4.6 cycles
  beside drawing with the VI off, 3.7 and 4.5 beside other commands, and 5.6 to
  5.95 while the VI reads the picture in anti-aliasing mode 0. A store with a
  writeback waits like a data fill. So 5 is up to 1.3 too high beside other
  commands with the VI off.
- Not used for these values: mode 2 at 1,280 bytes, where a loop with one fill
  takes this much longer a round, in Count (2 cycles). Here the
  wait is 3, and the loop adds some of its own: by the study's model about 0.15
  to 0.35 with a data fill or a store and 0.4 to 0.65 with an instruction fill.
  That fits beside drawing and is too long beside other commands.

  | The VI reads | Beside drawing | Beside other commands |
  | --- | ---: | ---: |
  | The megabyte drawn to ([v100](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v100_ntsc_001.txt)) | 3.28 to 3.53 | 2.87 to 3.30 |
  | Another one ([v101](https://github.com/Nekokabu/N64Research/blob/ac4def44fa49bde4f99747e404e682fc0f2b50dd/3_DK64_Desync/hw/task_timing_v101_ntsc_001.txt)) | 2.97 to 3.13 | 2.49 to 3.11 |
- Not included: the kind of command in work, where in RDRAM the transfer lies,
  mode 3 and widths that v56 leaves out, PAL's own factors, instruction fills
  from the megabyte that the VI reads (1.57 times in modes 0 and 1 and 1.24 to
  1.38 in mode 2, in v56), uncached CPU accesses (2.7 for a word store in v42),
  CACHE Fill I, Hit Writeback I and Create Dirty Exclusive, PI, SI and AI DMA,
  and the time that Fill I, uncached CPU accesses, writebacks without a fill
  and RSP DMA lose to the RDP. With the VI off and
  mostly loads and state commands in work, the study's patches 0059 and 0060
  have 1.7 to 6.3 for a data fill, 1.7 to 7.1 for an instruction fill and 6.9
  to 7.5 for a fill with its writeback.
- The research runtime `research/pinch64-hybrid` counts its own cache fills and
  does not charge them.

##### Status and command intake

DMA_BUSY is set while fetched doublewords
have not reached DPC_CURRENT, also while their fetch waits for the
command buffer (intake below).
CBUF_READY is clear only while such a fetch has not begun, so it reads 1
when idle and through a fetch's latency. Each DPC write that frames
commands sets CMD_BUSY from the arrival of its first fetched doubleword
until the later of the last framed command's issue (its four command
ticks) and four ticks after its last doubleword arrives; an interval
that reaches the previous one extends it. The last command's additional
service and a final SYNC_FULL's drain are excluded. Accu64 #1405 reads
`0A0` with CURRENT at END while its final 512-byte LoadBlock still runs,
and VYR1 never reads CMD_BUSY after raw MI.DP and on 8 of 48 visits reads
it clear 25–115 Count before. Pinch64 clears it 30–32 Count before
SFR1's bare and NoOp edges and 58 before its PipeSync edge.
In the Accu64 two-upload fixture (2,048- and
3,200-byte width-one RGBA16 LoadBlocks at 384- and 1,024-Count END gaps)
the console reads `170` or `178` during the upload before the second END
and `0A8` once the first group has finished; the model reads the same,
START_GCLK aside, at every tick of each bracket, the NoOps queued behind
the upload keeping CMD_BUSY set. After the second END the console reads
`170` at +893–971 Count, `0E8` at +989–1,005 and `0A8` at +1,022–1,037.
The model reads `170`, `160`, `1E0`, `0E0` and `0A0` (START_GCLK aside):
the console's readings in order but late, with TMEM_BUSY falling at
+1,041, DMA_BUSY at +1,079 and CMD_BUSY at +1,081, and `0E0` lasting four
ticks. With CURRENT still at START the model reads `1A8`, as Accu64 #1023
does. Not modeled: START_GCLK, which follows PIPE_BUSY while the
console's differs with read order (`170` or `178` at one cut); the
PipeSync arm's `1F8`; CBUF_READY clear with no fetch pending (#1023's
`068`, #1035's `060` and `068`), which this definition cannot produce and
which suggests the console bit tracks buffer occupancy. #1023's and
#1035's CMD_BUSY at END follows draws and has not been compared with
their modeled time (above). #1124's list that settles with CMD_BUSY and
DMA_BUSY held after a FullSync is missing, as the model runs on to END.

DPC_CURRENT reports the command intake in guest time, while fetch, framing
and RDRAM publication stay at the write. The DPC takes up to 30 doublewords
of one transfer per group. The first reaches CURRENT 56 ticks after a
fetch begins and the rest every two ticks. A new group waits for the
previous fetch to finish issuing and the command holding its last
doubleword to start. After CURRENT reaches the previous END an extension
may fetch into the unused part of that group with the same latency.
In [FEP1](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/graphics-scheduling.md#matched-rgba16-fill-pacing-across-scanout-modes)
four offers of 10, 6, 6 and 7 doublewords at intervals of 2,048 Count
reach terminal CURRENT 5–46 Count after the final END while the first
fill still runs. Pinch64 takes 34 Count. Sharing space while CURRENT
still trails the previous offer remains unqualified.

CURRENT never moves back, and a transfer's START shows before its first
fetch arrives. In the LBI1 and LIA1 arms CURRENT first moves 11–48 Count
after END, reads START + 240 at +64, refills past 240 bytes 58–98 Count
after END for the masks and after each upload ends for the uploads (18–153
Count after TMEM_BUSY falls for the closed 3,200-byte arm), and reaches END
before or near raw MI.DP. SFR1 and RFO1 read a short list's terminal CURRENT
1–36 Count after END. Against the command times above these brackets admit a
48–68-tick latency at two ticks per doubleword. Not modeled: visible
scanout, command execution waiting for intake, fetch-ahead while FREEZE
holds a transfer, FREEZE set after a fetch (CURRENT runs through what was
already scheduled), and fetches that join doublewords from separate writes.
Writes that compare against CURRENT, such as an incremental END below it,
use the fetched position.

A SYNC_FULL records the work through that command. Later commands cannot
postpone its interrupt. Each SyncFull has its own edge, and ClearDP only
acknowledges the asserted source. A later transfer or partial command keeps
the pipe active when an earlier sync completes. The shared device deadline
bounds CPU execution, stalls and idle advances. An RSP submission can bring
it forward during an idle window. The DPC budgets up to 2^21 distinct future
edges, enough for one transfer of SyncFulls through the whole 24-bit END −
START range. A write exceeding this host budget or representable guest time
stops as unsupported before any transfer effect.

A command whose remaining doublewords lie beyond DPC_END waits for a later
transfer.
Framed commands, with opcode lengths from [RDP commands rev.
5947](https://n64brew.dev/wiki/Reality_Display_Processor/Commands?oldid=5947),
go to a host capture drained by `Machine::take_rdp_commands`. The capture
never stalls the guest. Past 2^20 doublewords between drains it records
`incomplete` and drops later commands. Draining changes neither guest state
nor the fingerprint. A command that reads or writes
RDRAM (triangles, texture and fill rectangles, TLUT, block and tile loads)
has its effect within the submitting store, so all later observers see that
output. Without a renderer, the default, a store whose
transfer would complete such a command stops as unsupported before any
effect. A host that renders selects `RdpOutput::Host` with
`Machine::set_rdp_output` while the DPC is at reset. The store then retires
and `run` returns `RdpOutputPending`, and does so at every later call, until
`Machine::complete_rdp` applies the renderer's RDRAM writes. Because the
hold comes before interrupt delivery, a DP interrupt raised by the
submission is observable only after completion. The rest of the store's tick
(COP0 timers, device, SI, AI, PI and SP DMA progress, and the RSP clock) is
deferred until the next `run` after completion. The renderer therefore reads
and writes RDRAM exactly as the store left it, before any same-tick DMA. It
reads its inputs with `Machine::read_rdram_for_rdp`, which has no guest
effect and uses the RI chip map at the store's access time. Completion
validates every write against that map before applying any. Host input is
accepted only at finished tick boundaries. Until the tick finishes, test
writes are refused with `UnfinishedTick`, `run_rsp` offers no RSP entry, and
`set_controller` changes nothing. A manual RSP step or a test write could
otherwise observe or change memory ahead of the tick's own SP DMA progress.
Save contents read in this state predate any PI or SI completion due in the
tick. An RSP MTC0 that completes an RDRAM command under `RdpOutput::Host`
retires the same way. A manual `run_rsp` then stops with
`RspExit::RdpOutputPending`, counting the move. On the CPU clock the RSP
step is the last work of its tick, so `run` stops with `RdpOutputPending`
after a finished tick and owes no tail. Completion lets the next `run_rsp`
or `run` continue, and the renderer's reads use the RI map at that finished
tick. Until completion, the same host inputs are refused as during a CPU
hold, because the renderer's RDRAM writes are still owed even though the
tick has finished. A host whose drained capture is `incomplete` cannot
produce the writes and must not complete. The output mode is session
configuration, but it decides whether a later store completes or stops. It
is therefore carried in the snapshot and fingerprint with the submission's
progress.

For a CPU-clocked RSP submission containing only draws or only texture
loads with state or pipe commands, the rendered reference session can
publish that pass together with a following draw. It synchronizes the
renderer mirror to the first submission and queues a pass flush. The machine
can advance cached CPU work and RSP ticks within a bounded window. A device
deadline or a possible observer ends the window. Each mapped SP DMA beat
and each RDP command fetch must avoid the first pass's RDRAM output. A
texture load writes TMEM, so guest DMA may update its original backing bytes
while the renderer still reads the submission's version from its mirror.
The DPC frames the next transfer before committing it. A load, SyncFull,
unsupported effect or second backing effect in that transfer closes the
window before the transfer writes the DPC. Ordinary execution retries the
owed RSP tick after publication.

The window requires an identity RDRAM map. When SP DMA writes in the
interval, both passes' outputs and the following draw's full color, depth
and hidden-memory footprint must avoid the dirty pages. After a texture
load, the renderer uses the depth address masked to installed RDRAM as in
its native-scale shader and mirrored page tracking. Both complete planes
must fit without wrapping and remain disjoint. A joined pair keeps both
render passes in order and publishes their output and TMEM at one
completion. Unrelated DMA pages stay dirty for the next upload. Field
output and session checkpoints occur after publication, apart from the sent
fields described below.

A rendered reference session can instead defer publication
(`Machine::set_rdp_deferral`, on unless `PINCH64_RDP_DEFER=0`). A submission
that would stop with `RdpOutputPending` retires and completes its tick, and
the DPC keeps a conservative footprint of the pending output
(`rdp_footprint.rs`). Its coarse level marks 4 KiB pages. Draws cover color
and depth down to the row of the primitive's lower edge or the scissor's,
whichever is higher on the screen.
The renderer makes a pass as tall as its lowest primitive, and other draws of
the batch add their own rows. Rectangles include the whole row of their lower
edge, and one that is inverted or fully clipped keeps the whole scissor. For
guest accesses the DPC also tracks up to four draw ranges, enough for a color
and depth pair even if both wrap. Each covers the full image width from the
scissor's upper row to the exclusive lower edge, rounded up to a whole row
(at least one). The renderer also loads the rows above the scissor into its
tiles, but never uses or stores them, and Super Smash Bros. keeps variables
there. An inverted or fully clipped rectangle keeps every row from zero.
Round the byte ranges outwards to 64 bytes to keep cache lines, native words
and hidden halfwords together. A fifth separate range joins the nearest one,
gap included. Readback always retains the page bound from row zero, including the
extra row at an integral lower edge.

When Set Other Modes explicitly disables both Z comparison
and Z update, the draw needs only the color plane. The pinned renderer
still initializes tile depth, but its depth test ignores that value and
the shader cannot mark depth dirty. Neither the machine's dependency
check nor host readback needs a separate depth range for such a draw.
Keep earlier ranges, color aliases, texture reads, the Z image binding
and render pass boundaries. Either Z control restores the full depth
bound for subsequent draws. paraLLEl-RDP reads each line of a texture load in
doublewords from the line's own start, so a load covers whole doublewords,
and a TLUT load 16 bytes more. Within a page, loads are kept in 64-byte
blocks, because games change data right behind a texture. Further
submissions join the same deferred batch and extend its footprint. An
incoming transfer that would overflow the capture first publishes the old
batch, then retries before committing its DPC write. A transfer that reads
pages the batch writes joins it too, and the host keeps the two in separate
renderer passes (below). Within a single DPC write,
the renderer receives the same uninterrupted command stream as under
immediate publication. Every
guest access to RDRAM checks the footprint before it has an effect:
instruction and data cache fills and victim writes, uncached loads and
stores, cache operations, DPC command fetches, and RDRAM and RI register
writes. Reads and writes that intersect a draw range, and writes to a
block read by a texture load, make the output pending. The access stops
before taking effect and retries after completion. A DMA start (SP, PI,
SI or AI) whose RDRAM span conflicts does the same, and a submission
whose footprint meets a DMA still in flight is published at once.
An RSP access is refused through its owed-tick mechanism,
so `run` stops with `RdpOutputPending` before the RSP step. That owed tick
then runs before the engine reports a request boundary its tick already
reached, as the move does under immediate publication. The host publishes
the whole batch with one sync and one readback at the first conflict,
field presentation, budget exhaustion or halt. The renderer already starts
a pass whenever the color or depth image changes. Across a recorded boundary
with unchanged images, the host ends the current renderer pass where
pass-local state can differ from a reload of the bytes an earlier
submission stored. That is color other than RGBA16 or 32-bit, and color and
depth images that meet in RDRAM over the lines the pass can initialize,
including at one raw base. Bound this height across the batch for each
image configuration. The renderer clips it at the exclusive scissor edge,
so a fractional last line counts and an integral edge starts the first
excluded line. Rectangles keep that full bound. For triangles the clipped
lower edge contributes even if the triangle generates no spans. The
separate rectangle readback allowance still covers the encoded edge row.
A pass loads its textures before it draws and stores its output when it ends.
So a submission with a texture load that can read, by page, what an earlier
submission drew in the same pass starts a fresh pass. The renderer's own feedback
check only compares the declared image base. A later draw over texels that an
earlier load reads needs no pass of its own.
Also start a fresh pass at a submission containing a draw
followed by a texture or TLUT load. The renderer checks the declared
texture base against the accumulated pass height. An earlier, taller draw
can make the renderer flush before that load, changing whether it sees the
new submission's own stores at an offset from the base. Keep the original
submission intact so the renderer makes the same decision as under
immediate publication. Upload and primitive limits also end a pass, so a
longer merged pass can flush at a different point before the load. Only a
load that reads the bytes of either image within the batch's bound height
can see that difference. A load whose read, as the machine's footprint
bounds it, misses both images up to that height leaves the boundary to the
image rules. An unknown texture image keeps the boundary.
The renderer worker
can submit several complete passes together under its existing queue
limits. Field and checkpoint observers see the published bytes in the same
order as under immediate publication.
The guest submission tick and outstanding upload work determine DPC
status and interrupts independently of publication. Deferral changes
neither register timing nor interrupt delivery. Session snapshots,
restoration records, manual RSP runs and test writes refuse a deferred
batch. State digests taken while output is deferred are
comparable only with each other.
A renderer failure surfaces at the batch's publication rather than at the
submission, so the host halts after any audio, IS-Viewer text or save writes
the guest produced in between. Any request without deferral publishes
deferred output on entry. Register work, data-cache hits
and cache walks that cannot issue a writeback need no check. A cached
store may dirty a line on a page the RDP writes. The dirty line stays
distinct from RDRAM, just as in ordinary execution. A data-cache fill in a
resident run checks the line and any dirty victim
against the deferred footprint, as stepping does, and leaves the fill to
stepping where that check would publish.

##### RDP state at restore

The machine also keeps the RDP state that a fresh renderer would lack.
Command framing records the latest value of each state command: the keys,
convert, scissor, primitive depth, other modes, the fill, fog, blend,
primitive and environment colors, the combiner, the texture, Z and color
images, Set Tile for each tile, and each tile's size. Load Tile, Load Block
and Load TLUT also set their tile's size from their own fields, as
angrylion-rdp-plus does unconditionally; paraLLEl-RDP skips that for a load
that does nothing, so the record can differ from that renderer there.
TMEM changes only through loads, and every load reads RDRAM, so each change
ends a host-rendered submission: the host returns TMEM with
`Machine::finish_rdp_submission`, and the machine stores it. `complete_rdp`
and `complete_rdp_with_hidden` leave the TMEM record unchanged. Both are in
snapshots and the fingerprint, and `Machine::rdp_state` returns them in
replay order. It returns nothing while a submission awaits the host, because
the record then holds that submission's state commands but TMEM from before
it. Restoring a machine snapshot restores no renderer: a host that adopts
`RdpOutput::Host` rebuilds its renderer from that record after each restore,
and must not snapshot while a submission is pending. Texture reads at their modeled time
beyond what the mirror provides are not connected yet. See [RDP interface rev.
5765](https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765).

##### Hidden RDRAM

Hidden RDRAM is guest state. Each RDRAM byte has a ninth bit that only the
RDP and VI use, for example for antialiasing coverage
([RDRAM rev. 5375](https://n64brew.dev/wiki/RDRAM?oldid=5375)). A profile
with a DPC keeps one value per RAM halfword in paraLLEl-RDP's layout: bit 1
is the even byte's ninth bit and bit 0 the odd byte's, as in ares
`n64/rdram/hidden.hpp`. The values are
indexed like RAM, so they follow the RI chip map. At power-on every
value is `0b11`. Hardware leaves the power-on value open; paraLLEl-RDP
clears its buffer to it, and ares points its hidden RDRAM at that buffer. The
Expansion Pak adds values at the same power-on state.
`Machine::read_hidden_rdram_for_rdp` reads them like
`read_rdram_for_rdp`. Hidden bits read as stored, at any RDRAM current
setting. `Machine::complete_rdp_with_hidden` applies a submission's hidden
writes after its data writes. It rejects an odd start or a value above
`0b11`, and nothing is applied on error. `complete_rdp` leaves hidden RDRAM
unchanged. Restore brings hidden RDRAM back with the rest of RAM.

Every RAM write that updates hidden RDRAM also records its 4 KiB pages for an
RDP host, and so does a replayed test write.
`Machine::take_rdram_writes_for_rdp` returns and clears that record, or
`None` when any byte may have changed: at the first call, after a restore or
Expansion Pak installation, without hidden RDRAM, and whenever RI's mapping
is not the identity at this call or the previous one (other chip decoding, or
a device below stable current, whose reads change over time). RDP completions
are not recorded, since their host made them. The record is host
bookkeeping, not guest state: snapshots and digests leave it out, and it never
changes guest behavior. Taking the record clears it, so one host owns it. The
[core writer tests](../crates/pinch64-core/tests/rcp/hidden_rdram_writes.rs)
check each writer's record. After each update, debug builds of the session
renderer check that it holds exactly the machine's RDRAM and hidden RDRAM.

Other RDRAM writes set the ninth bits from the written data, following ares
`n64/rdram/hidden.hpp`. A transfer whose byte mask covers both bytes of a
halfword sets both bits to the odd byte's LSB. A masked byte alone sets bit 0
to its LSB if it is the odd byte, or clears bit 1 if it is the even byte.
HailToDodongo's repeater64 "RDRAM 9th Bit" demo relies on the uncached
halfword and odd-byte cases on hardware
([HiddenBits.cpp](https://github.com/HailToDodongo/repeater64/blob/main/src/demos/HiddenBits.cpp),
MIT); the other cases are comparator evidence. Uncached CPU stores are one
transfer each, so partial stores (SWL, SWR, SDL, SDR) apply their byte mask;
ares splits them into byte and halfword writes with the same ninth bits.
Data and instruction cache writebacks write their whole line, at writeback
and not at the cached store. SP and SI DMA write whole beats. An MI repeat
write covers the bytes from its store lane to its count, split in two where
it wraps to the start of its RDRAM row, as ares `writeRdramRepeat` does. PI
DMA writes one byte at a time, as ares does, so a halfword it writes keeps
bit 1 clear and bit 0 at its odd byte's LSB. This is the least supported
case: no hardware source covers it. Test writes (`record_test_write`) and
direct program loads are host input and leave hidden RDRAM unchanged. MI
EBUS test mode reads and writes the ninth bits directly; MI_MODE writes with
an EBUS bit still stop as unsupported.

#### Direct cartridge snapshot

`Snapshot::to_bytes` and `Snapshot::from_bytes` persist a snapshot (D31). The
bytes are tag `pinch64/snapshot/v3` plus a zero byte; the SHA-256 of the
core crate's Rust sources and enabled features, computed by its build script;
the layout's SHA-256, also from the build script (below);
the cartridge image and PIF ROM SHA-256s, each after a presence byte; the
payload length (LE u64); the payload; and a CRC-32 (IEEE, LE) of all
preceding bytes, which only has to detect damage and stays cheap enough to
encode every frame. The payload is serialized in place after the header.
The payload is every snapshot field in Serde's derived layout, encoded by
Postcard, except the shared ROM, the PIF ROM, Transfer Pak Game Boy ROMs (named
by their digests), the AI's memoized sample deadline, the RI chip decode and
the TLB's recent lookups. A private state type keeps the snapshot's Serde
implementation out of the public API. `Machine::snapshot_bytes` borrows RDRAM
and its hidden bits during encoding. It uses the same field list and yields
the same bytes as an owned checkpoint. Small value types inside the state,
such as addresses, CPU observations and controller state,
expose their Serde derives. The layout follows
the Rust types, so `Snapshot::from_bytes` refuses bytes from any other core
build as incompatible rather than reinterpreting them; they are pre-release
states, not a compatibility promise. `Snapshot::from_any_build`, which the
standalone player and libretro's ordinary state loads use, also accepts another build whose layout digest is the
same, and reports which it was. The
[build script](../crates/pinch64-core/build/layout.rs) computes that digest
over the definitions that the snapshot reaches: serialized fields and variants
in order, Serde attributes, type aliases, constants behind array lengths,
adapters with the functions they call and hand-written implementations, each
with its file and the imports that lead there. It writes them to
`snapshot_layout.txt` in the crate's build output. Where a name could mean
several definitions all of them count, so an unrelated one can change the
digest. The build fails when the snapshot reaches something the script can't
follow, such as a macro, a `cfg`, an associated constant, another Serde
attribute or an unknown call in an adapter; the module documentation names the
gaps that are left. The digest can't see what a stored value means or its
valid range, nor Postcard's own format and how the payload is framed. Raise the
version in the tag when one of those changes. Decoding requires a machine with the same image, PIF
ROM, mounted Game Boy ROMs, RDRAM size, EEPROM mode and the same machine parts, buffer
sizes and save board. It refuses truncated, extended or corrupt bytes, and
builds the snapshot before anything is restored. Values inside the parts are
trusted to come from an encoder of the same layout: the trailer detects damage, not
crafted bytes. The RI chip decode is derived again after decoding and the TLB's
recent lookups start empty, so a state cannot carry a cache that disagrees with
its source; an RI chain of another size than the restoring machine's is
refused. `pinch64-host`'s `CartridgeSnapshot::to_bytes` adds its own v5 tag,
launch hardware (bit 0 Expansion Pak, bit 1 IS-Viewer, bit 2 buffered EEPROM),
optional renderer continuation, the optional SHA-256 of the session's active
cheats, whether this boot's cheats have started (boot-time codes are made
once) and core byte length. Restore requires the same active cheats. A
separate SHA-256 covers that header through the length followed by the core
snapshot's 4-byte CRC-32 trailer. This binds the renderer continuation to the
same machine checkpoint without hashing RAM twice. A change to the core
trailer format also requires revisiting this envelope. The decoder refuses
earlier envelopes and accepts trailing zero padding for libretro buffers. Its
tag changes when that envelope or the
continuation's meaning changes, which the core fingerprint does not cover.

Libretro can [prefix that snapshot](../crates/pinch64-libretro/README.md#controller-pak-checks)
when resuming a guest write requires knowing that its original session
checked the card at insertion. This records the origin of that checkpoint.
Only the receiving frontend chooses the current accessory and rollback
policy. The host snapshot and authoritative guest state stay unchanged.

The in-memory snapshot shares immutable ROM and copies the PI registers,
pending transfer, MI mask and mode, RI registers, SP local memory, scalar and
vector state, SP status and semaphore, any pending branch, execution clock, owed CPU stall ticks, SP DMA
cursor, progress and queued state, the DPC registers, partial command,
outstanding texture service and ordered SYNC_FULL deadlines, host command
capture, RDP output mode and submission stage, RDP state record and TMEM,
hidden RDRAM, and cartridge SI, AI, VI and save state when present. The
fingerprint uses the kernel test field order with the installed RAM (4 MiB,
or 8 MiB with the Expansion Pak) and tag `pinch64/cartridge-test-state/v56`
plus a zero byte. After the Count offset, insert the divider origin
(BE u64, initially zero). The offset now names Count at that origin.
A cold cartridge Count write sets it to the written value and the origin
to the issue tick plus two, saturating at the end of guest time. Until
the origin, the value stays fixed. Snapshots carry both fields. The
build schema rejects earlier serialized states. The fingerprint appends
the canonical ROM SHA-256 after the kernel CPU fields (absent on a 64DD
console with no cartridge), followed by DMEM and
IMEM in guest byte order, RSP PC and SP_STATUS (BE u16 each), and the
semaphore (one byte). The 32 scalar registers (BE u32s) follow, then a
one-byte pending-slot flag and, if pending, the BE u16 slot resume PC.
The 32 vector registers and the high, middle and low accumulator slices
follow, each as sixteen bytes in guest lane order, then VCO and VCC (BE u16
each) and VCE (one byte). The divider fields follow with the high result
(BE u16), a one-byte pending-input flag, and the pending high input
(BE u16) when the flag is set. If SP DMA differs from reset, an `SPDM`
marker plus a zero byte precedes the programmed addresses and the visible
address/length registers. The programmed and visible SP addresses are BE
u16, and RDRAM addresses and the visible length are BE u32. A flag records
whether a transfer is active and precedes direction, ticks to the next beat
(one byte each), and the row length field (BE u32). While the active
transfer holds the DMEM port, append `DMEM` and a zero byte. Another flag
indicates a queued request and precedes its direction and address/length
registers.
The fingerprint omits the entire DMA extension at reset. It appends an
`SPIR` marker plus a zero byte while an SP interrupt is pending.
InterruptOnBreak is in the existing SP_STATUS field.
While the RSP pipeline holds history, idle cycles, a paid wait, an owed
second instruction, an after-taken-slot or after-branch flag, or a pending
taken slot, the `SPPL` record described under the CPU clock follows.
Cold cartridge execution appends an `SPCK` marker plus a zero byte and a
one-byte pending tick flag. Tick phase derives from the saved guest time.
It appends the eight PI domain values as individual bytes in ascending
register address order, followed by the DRAM and cartridge address
cursors (BE u32 each), idle length readback, the completion and error
flags, and a pending-transfer flag (one byte each). A pending transfer
appends its direction (one byte, ROM to RDRAM = 0, SRAM to RDRAM = 1,
RDRAM to SRAM = 2, linear FlashRAM to RDRAM = 3, RDRAM to flash page buffer = 4,
unpopulated PI window to RDRAM = 5, RDRAM to unpopulated PI window = 6,
large-page byte-indexed FlashRAM array read crossing a 32 KiB boundary = 7,
halfword-indexed FlashRAM array read = 8, SummerCart64 data buffer to
RDRAM = 9, RDRAM to the SummerCart64 data buffer = 10, 64DD to RDRAM = 11,
RDRAM to a 64DD buffer = 12, RDRAM to SummerCart64 SDRAM = 13),
remaining requested bytes and
current buffer's fetched and published byte counts (BE u32 each), the start
guest tick and the cumulative deadline in half CPU ticks
(BE u64 each). Direction 5 appends its current open-bus latch (BE u16).
Direction 7 appends the initial flash region index (one byte, 0–3).
Direction 8 appends the starting halfword index (BE u16). The PI cursor
and domain page size determine subsequent page selections.
A pending ROM write appends `PIPW` and a zero. A pending ignored save
write (empty window, beyond linear SRAM or beyond the Matsushita array)
appends `PIEW` and a zero. A pending SRAM write appends
`PISW`, a zero and the store's starting physical address (BE u32). A pending
IS-Viewer write appends `PIIW`, a zero and the same address, and a
pending SummerCart64 write `PI6W`, a zero and the same address, and a
pending 64DD write `PIDW`, a zero and the same address. Each
appends the latched word (BE u32), its start retirement and its duration
in half CPU ticks (BE u64 each).
The MI mask
and packed Repeat flag and count follow, one byte each. When Upper is
set, the bytes `MIUP` and a zero follow. Cause.IP2 is derived from the
stored SP, PI, SI, AI, VI and DP flags and the MI mask.
The RI registers follow as individual bytes in MODE, CONFIG, SELECT
order. The next RI byte is the applied current source. Values 0–63
represent a latched manual input, 0x40 is automatic and 0x80 is unloaded.
The shared broadcast Delay follows as a big-endian u32, with zero
representing the initial unprogrammed phase. A latched missing acknowledgement
adds `RIACK` and a zero byte. If any refill row is known, append `RIROW`,
a zero and eight BE u16 values in bank order. Use 0xffff for unknown,
otherwise the row index within the bank with bit 15 set for a replacement
writeback or bit 14 for a VI request. If chip registers differ
from reset, the `RICH` marker and a zero precede the DeviceId, Mode and
RefRow in chain order as BE u32 values. Nonzero RasInterval state adds
`RIRA`, a zero byte, and the BE u32 RasInterval values of the installed
chips in chain order.
Nonzero RI_REFRESH adds `RIRF`, a zero byte and the BE u32 register value.
The cold chip-address map adds `RIDM` and a zero byte. The map derives
from the saved RI and chip registers. An installed Expansion Pak adds
`RIXP` and a zero byte; its chip fields follow the two base devices in
chain order, and RAM is 8 MiB.
If the DPC differs from reset or uses `RdpOutput::Host`, `DPCS` and a zero
byte precede DPC_START, DPC_END, DPC_CURRENT and the running transfer's end
(BE u32 each). A flags byte follows with START_PENDING, END_PENDING, XBUS,
FREEZE, a pipe opened since the last framed SYNC_FULL and the DP
interrupt in bits 0–5, host output in bit 6 and FLUSH in bit 7.
The output-stage byte is 0 when idle, 1 awaiting the host after a CPU
store, 2 applied with the store's tick still to finish, 3 awaiting the host
after an RSP move, or 4 during deferral. Then the partial command's word
count (one byte) and its words (BE u32) follow. The host command capture
is excluded.
When a DPC counter origin or accumulated pipe count is nonzero,
`DPCT` and a zero byte precede the 24-bit clock origin, pipe origin and
accumulated pipe count (BE u32 each).
While FREEZE holds command work, `DPLD`, `DPCB` and `DPTM` below are
evaluated at the hold point instead of the current tick. `DPIN` then
writes the next group's start if it is after the hold point and the
current tick otherwise, and `DPTL` appears while that start is after the
hold point. `DPHP` and a zero byte then the hold
point (BE u64) follow the TMEM fields; after a stall, `DPHS` and a zero
byte do.
For outstanding command work, `DPLD` and a zero byte precede the work's
end (BE u64, zero once no later than the current tick), the number of
future sync edges (BE u32), and each absolute deadline in order (BE u64).
The decoder checks the budget, order and interval. A CPU store awaiting
publication or its tick tail can still owe an edge at the current tick.
PIPE_BUSY includes any pending sync.
Snapshots also clear the end of finished work when the sync queue is
empty. This gives the same checkpoint whether or not a device tick has
cleared it yet. With a queued sync, the snapshot keeps the end even if
the edge is due on the unfinished tick.
Active command intervals follow `DPCB` and a zero byte. While intake
can still affect the guest, `DPIN` and a zero byte precede reported
CURRENT (BE u32), the later of now and the next group's earliest start
(BE u64) and each pending arrival's first tick, address and doubleword
count (BE u64, u32, u32). When a partial group remains in use, `DPTL`
and a zero byte precede its used doublewords (one byte). Snapshots retire
that count when the group drains. A nonzero TMEM counter or outstanding
TMEM intervals add `DPTM`, a zero byte, the counter (BE u32) and those
intervals. Both interval lists use BE u64 pairs of rise (at least now)
and fall, excluding intervals already over. For CMD intervals, both the
digest and snapshot determine what is over only through the first queued
SyncFull if it is due. The digest also clamps the rise to that earlier
tick. Traffic can still move later edges when the DPC settles the sync,
including traffic from a DMA retried after an RSP pause.
When any RDP state command has been framed, `RDPS` and a zero byte precede
the BE u32 mask of recorded slots and each recorded command doubleword
(BE u64) in slot order. When TMEM is not all zero, `TMEM` and a zero byte
precede its 4096 bytes in hardware byte order. Either makes the DPC differ
from reset.
`HRDR` and a zero byte then precede hidden RDRAM, one byte per RAM
halfword in RAM order.
The cartridge fingerprint then
appends the SI, EEPROM and Controller Pak fields described below, followed
by the cartridge AI fields, the VI fields described under
[cartridge video interface](#cartridge-video-interface), and then the parallel save
board type (0 absent, 1 single-window SRAM, 2 Matsushita FlashRAM, 3 banked SRAM,
4 contiguous 128 KiB SRAM, 5 MX29L1100). Each SRAM type appends its full
storage in ascending window/address order. Type 5 appends the first-D2
flag, stale-status flag (one byte each) and last halfword read (BE u16).
Both FlashRAM types then append all committed 128 KiB, the page buffer,
mode, status, encoded erase setup and a pending flag. An erase setup is
0 when absent, 1 for the chip or 2 plus the sector number. Pending state
appends the deadline (BE u64) and an operation byte. Operation 0 appends
the same erase encoding. Operation 1 appends the page number (BE u16).
An attached IS-Viewer board then appends `ISVW`, a zero and its 64 KiB
of RAM in guest byte order. Emitted text is host output and is excluded.
An attached SummerCart64 board then appends `SC64` and a zero, then one
byte each for the unlocked flag, unlock step, armed lock flag, last command,
error flag, USB and AUX interrupt masks, ROM write enable and save type.
The two arguments, the two results and the next SD sector follow (BE u32
each), then the 8 KiB data buffer. A board without a card ends with a zero
byte. With a card it appends a one, its initialized, locked and byte-swap
flags (one byte each), the image's SHA-256, the number of written sectors
(BE u64) and each written sector's number (BE u32) and 512 bytes in
ascending order. Then come the number of SDRAM pages the guest wrote
(BE u64) and, in ascending order, each 4 KiB page's number from
`0x10000000` (BE u32), its bytes and its 512-byte written-byte mask, least
significant bit first.
An attached 64DD then appends `64DD` and a zero, the IPL's SHA-256, the
disk's SHA-256 (zeros without a disk) and a disk-present byte, the number
of written blocks (BE u64) and each written block's LBA (BE u16) and bytes
in ascending LBA order, the 1 KiB C2 buffer, 256-byte sector buffer and
64-byte microsequencer RAM, then ASIC_DATA, the kept status bits, the
error flags, the kept BM_CTL bits, the kept BM_STATUS bits, ASIC_CUR_TK
and the drive ID (BE u16 each), then one byte each for the current
sector, microsequencer enable, host sector bytes, sector bytes, sector
block, disk type, mechanism interrupt line, BM interrupt line and seek in
progress, the standby and sleep delays (one byte each, 255 when disabled,
each followed by an enabled byte), the six BCD clock bytes (year to
second), the tick its current second began (BE u64), and the ticks the
command in progress completes, the buffer manager's next step and the
motor's next change (BE u64 each, all ones when none).
The CPU stall model then appends `CPST`, a zero, the owed stall ticks
(BE u32), and the prior COP1 result register (one byte, 0–31 or 255 for none).
Only a pending Count writeback appends `CTWB`, a zero, and the destination
register (one byte, 1–31).
A pending instruction from an invalidated line appends `IFWD` and a
zero. The cache digest already includes its bytes. The snapshot records
the flag and requires a retained invalid line with the preceding Index
Invalidate I and a same-line successor.
An outstanding successor after interrupt unmasking appends `INTD` and a
zero. A snapshot can record it alongside a held read. The interrupt
source can change before the successor issues.
An outstanding CPU DMEM read appends `DMRD`, a zero byte, then the
fetched instruction and its accrued fetch stall in ticks (both BE u32).
Snapshots preserve the same read through the last DMA beat until the
CPU takes the grant.
When any uncached RDRAM store service remains, append `STBF`, a zero
and four one-byte remaining durations in half CPU clocks, oldest first.
An expired entry contributes zero. Snapshots use the same four relative
durations, including all zeros for an empty buffer.
If a dirty replacement still reserves D-cache refill service, append
`DRFL`, a zero and one byte of remaining half CPU clocks. If any indexed
writeback service remains, append `IXWB`, a zero and one byte of remaining
whole CPU clocks. Snapshots store the same relative durations, zero
when expired. Reject reservations without the timing model or beyond
the bound allowed by unpaid stalls.

If a CPU SP_STATUS store can still delay readback, append `SPWR`, a
zero and one byte of remaining CPU clocks. Snapshots store this byte,
zero when expired. A live duration requires the timing model and an
RSP. It must be one to five clocks, consistent with the elapsed CPU
time and at least one tick since issue.

### Cartridge SI, EEPROM and Controller Pak

Uncached SI word accesses share the diagnostic transfer engine. WR64B
latches the RDRAM frame at issue. When busy clears it publishes the frame
to PIF RAM and configures Joybus if control bit 0 is set. With the IPL3
CPU stall model, busy clears and raw MI.SI rises 4,700 CPU ticks
(2,350 Count) after a timed upload starts. Accu64 brackets WR64B issue to
raw MI.SI at [2,294–2,410 Count](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L1436-L1440),
[2,300–2,938 and 2,317–3,129](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L211-L216),
with busy and IRQ clearing together. The PIF then holds PIF RAM until
6,320 ticks after the start: a direct read waits until then, and so does
the start of a further upload. In
[the read-history capture](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L511-L516)
a fresh LW issued just after ACK returns 4,121–4,248 Count after the
offer. Less the 2,000-tick settled load, the release lies at 6,242–6,496
ticks. [n64-systembench](https://github.com/rasky/n64-systembench/blob/845635c68c759c92595edaf5369e76332ebb321d/src/main.c#L196-L204)
times back-to-back uploads to busy clear and averages its
[PIF RAM baseline](https://github.com/rasky/n64-systembench/blob/845635c68c759c92595edaf5369e76332ebb321d/src/main.c#L597)
of 4,065 RCP cycles (6,098 ticks) over ten runs less the fastest (the
first) and the slowest. With
each later upload issued about 120–300 ticks after the previous busy
clear, the release lies at 6,218–6,398 ticks. The hold is in the
cartridge fingerprint as `SUPH`, a zero byte and the big-endian u64
release tick, after any `SR4B`. A WR4B hold does not delay an upload,
since no capture times that order. Joybus preparation starts at the IRQ,
since its captures measure from raw MI.SI. The model does not resolve
individual beats.

At timed WR64B completion, SI_DRAM_ADDR advances to the last
eight-byte burst (+56), as checked before ACK in
[Accu64 #545 and #546](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L1150-L1195).
ACK preserves the cursor. A following RD64B uses that address unless
the guest sets another one. An in-place reply requires resetting the
address. The pending transfer tag in the cartridge fingerprint is 3
for a timed upload, 1 for an untimed upload and 2 for a read.

Diagnostic uploads retain two ticks and their original source address.
RD64B runs prepared commands and
latches the response at issue. On a normal timed cartridge boot, when
all four controller channels are skipped and an EEPROM is present,
these live channel 4 packets delay RDRAM publication and SI completion.

A configuring WR64B starts preparation at upload completion. Service
starts at the later of preparation expiry and RD64B issue. The first
read consumes preparation. A subsequent read pays only service. Padded
here means one FF between the four channel skips and the TX header.

| Opcode | TX/RX bytes | Preparation (ticks) | Service (ticks) |
| --- | --- | ---: | ---: |
| STATUS (00) | 1/3 | 25,050 | 35,500 |
| STATUS padded | 1/3 | 26,100 | 35,500 |
| READ (04) | 2/8 | 25,050 | 54,500 |
| READ padded | 2/8 | 26,100 | 54,100 |
| WRITE (05) | 10/1 | 25,050 | 57,100 |

These nominal values use NTSC console observations with SummerCart64
emulating 4 Kbit EEPROM. One CP0 Count spans two guest ticks. For
[WRITE and STATUS](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L148-L191),
early WRITE replies complete 41,040–41,094 Count after the raw WR IRQ.
The 8,192 wait gives 41,042–41,131. Subtracting the settled service
of 28,550 Count admits 12,525 for preparation in both. Padded STATUS
uses 30,800 total within the observed 30,720–30,810. The unpadded
control takes less time and shares the stock preparation estimate.

The [staged reads](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L1349-L1361)
supply settled service and short-gap reply ranges. The nominal waits
exclude ACK and setup, so they are lower bounds on issue gaps. The
stock READ interval of 39,775 Count from WR IRQ to RD IRQ fits the separate
[short-gap raw IRQ observations](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L1427-L1451).
This comparison excludes upload time. Our 2,350 Count upload IRQ falls in
the 2,294–2,410 Count measured there, so the issue-to-reply times now
include it. The preparation split is inferred.
Other padding uses the stock times.
Both capacities and busy replies use the same estimates. Programming
and busy sampling still start at RD64B issue. Retail chip timing and
the exact programming edge remain unqualified.

#### Controller poll timing

On the same timed path, standard controller polls have separate
preparation and service times. Each packet sends one byte and all
packets use the same opcode. READ (01) receives four bytes per port.
INFO (00) and reset/identify (FF) receive three. The list must address
consecutive ports from P1 with no other active channel. libultra's
`osContSetCh` can select two or three ports, where the cohorts cover only
READ with every addressed pad responding. The other rows, marked *fit*,
use a base plus a cost per absent and per responding addressed port,
fitted to the service rows (fresh cohorts minus the preparation estimate
below). READ uses 7,200 Count base, 9,900 per absent and 12,200 per
responding port, within 100 Count of every READ row. INFO and reset have
only one- and four-port rows, so their fits interpolate across port count:
INFO uses 7,400 base, 10,750 and 11,500 (within 100), and reset uses
7,200 base, 10,800 and 11,350 (within 150). Fitted to its one- and
four-port rows alone, READ gives the same coefficients and predicts its
measured two- and three-port rows within 100 Count. A
retail game polls READ on two ports with one pad in a loop paced only by
the read, and the two-tick fallback starved its lower-priority thread.
A zero-port transaction uses the same schedule when every live channel
is skipped and the packet begins with an explicit end marker (FE),
optionally preceded by NOPs (FF) and up to four channel skips (00).
A configuring WR64B for these polls reserves 48,400 CPU ticks after
upload completion. RD64B latches the inputs and responding ports at issue.
Service starts at the later of issue and the end of preparation. The
following nominal intervals end at the last reply beat and MI.SI.

| Ports | Responders | READ | INFO | Reset/identify |
| --- | --- | --- | --- | --- |
| 1 | 0 | 34,200 | 36,200 | 35,800 |
| 1 | 1 | 39,000 | 38,000 | 37,400 |
| 2 | 0 | 54,000 *fit* | 57,800 *fit* | 57,600 *fit* |
| 2 | 1 | 58,600 *fit* | 59,300 *fit* | 58,700 *fit* |
| 2 | 2 | 63,400 | 60,800 *fit* | 59,800 *fit* |
| 3 | 0 | 73,800 *fit* | 79,300 *fit* | 79,200 *fit* |
| 3 | 1 | 78,400 *fit* | 80,800 *fit* | 80,300 *fit* |
| 3 | 2 | 83,000 *fit* | 82,300 *fit* | 81,400 *fit* |
| 3 | 3 | 87,600 | 83,800 *fit* | 82,500 *fit* |
| 4 | 0 | 93,600 | 100,800 | 100,800 |
| 4 | 1 | 98,000 | 102,200 | 101,800 |
| 4 | 2 | 102,800 | 103,600 | 103,000 |
| 4 | 3 | 107,200 | 105,400 | 103,800 |
| 4 | 4 | 112,000 | 106,800 | 105,000 |

All entries are CPU ticks. The zero-port service takes 14,600 ticks.
The one- and four-port INFO and reset/identify rows use nominal fresh
times inside the
[NTSC detection bounds](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/si.md#L141-L177).
The model uses one time per responder count, including where the
fixture saw an earlier INFO reply on port 2.

The settled four-pad READ interval uses [Accu64 #1033](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L620-L641),
55,958–56,086 Count on NTSC. The difference between 56,000 and a
fresh four-pad 80,200 Count gives the preparation estimate. Other
service times subtract that same estimate from nominal fresh timings.
The tests check [presence cohorts](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/si.md#L122-L160)
at a two-tick gap after upload and [one to four responding pads](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L682-L732)
and reset/identify with one or four pads at an 800-tick gap representing
the second fixture’s sentinel stores.
These gaps are model inputs. The console observations bound raw interrupt
timing, leaving the exact preparation curve, packed versus padded lists,
other settled intervals and repeated reads approximate.

At the same 800-tick gap the no-wire model gives first data at 29,756
Count and raw IRQ at 31,100. Both fit the padded #552 observations
above and the [#545 visibility ranges](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L1150-L1195).
The immediate terminator and settled service time use that extrapolation.

For these timed polls, RD64B publishes eight ascending eight-byte beats
to RDRAM. The first lands 2,688 CPU ticks (1,344 Count) before MI.SI,
inside all seven first-data to IRQ brackets above. The
[uncached observations](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/qualification/si.md#L783-L803)
show new first data alongside old last data, intermediate busy cursors
and a retained offset of +56 after ACK. The model advances the cursor
to the next beat after each publication, capped at +56. It interpolates
384 ticks between beats, commits the PIF reply, clears busy and asserts
MI.SI on the last beat. Exact spacing, cursor phase, simultaneous final
events and extending this pattern to all timed poll shapes are assumptions.
Other transfers retain their existing atomic publication.

A snapshot retains the latched reply, original destination, next beat
and its deadline. For a pending timed read the usual transfer deadline
is the next publication. The cartridge fingerprint also includes `JPBT`,
a zero byte and the zero-based next beat as one byte before any `JCHL`.
A resume never republishes an earlier beat over an intervening CPU store.

Snapshots preserve a pending preparation deadline. The fingerprint
appends `JPRD`, a zero byte and the big-endian u64 deadline before any
`JCHL`. Its expiry raises no interrupt. A new upload replaces preparation,
a committed direct PIF RAM write clears it, and an accepted read consumes
it. Repeated reads use only service time. Accessory block transfers use
the service described with the Controller Pak below. Other RD64B
transfers, including mixed command lists and untimed diagnostics, retain
two ticks.

#### Overlapping SI transfers

On the timed cartridge path, writing SI_DRAM_ADDR or issuing a supported
RD64B or WR64B during a pending RD64B sets SI_STATUS.DMA_ERROR
(bit 3). The active read continues to its original destination.
The rejected request reserves no memory and produces no interrupt.
For eight-beat reads an unaddressed
read after completion starts at the retained +56 cursor and overlaps the
last eight bytes. Applying the same busy rejection to atomically published
replies, including EEPROM and two-tick fallback reads, is an extrapolation
from SI ownership. Those replies retain their +60 cursor and original
deadline. Untimed diagnostics keep their separate overlap behavior.
See [Accu64 #500–507](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/si.md#L5-L39).
The error survives ACK and snapshots until reset. Its presence appends
`SDME` and a zero byte before any `JCFR` in the cartridge fingerprint.
During a timed WR64B we apply the same rejection to SI_DRAM_ADDR
writes and both supported starts. The upload keeps its latched source,
original deadline and final +56 cursor. A rejected read does not sample
controllers and a rejected upload does not latch a new frame.
[N64brew SI_STATUS](https://n64brew.dev/wiki/Serial_Interface?oldid=5663#0x0480_0018_-_SI_STATUS)
documents DMA_ERROR on overlap. Rejecting the second request agrees with
[Mupen64Plus](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/rcp/si/si_controller.c#L36-L51),
which [accepts address writes](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/rcp/si/si_controller.c#L139-L141).
Holding the address and setting the error on retarget alone, and
rejecting WR64B during either transfer, are provisional extensions of
the measured busy-read rule. The observations above do not establish
upload arbitration on a console. Direct PIF writes remain a separate case.

Each DMA asserts MI's SI source on completion. Writing SI_STATUS
acknowledges it. A prepared frame can be read again. The supported
frame has up to five commands with `00` channel skips, `ff` NOPs and
`fe` end-of-frame. If advancing past a packet would reach the end of PIF
RAM, preparation discards that channel and ends parsing. Earlier channels
stay prepared. A trailing TX header followed by `fe` reads that byte as an
RX length of 62 and can overrun the frame. The discarded channel's bytes
stay as written. See [SM5's advance rule](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L824-L863).
An unsupported packet that fits still stops before a DMA is armed.
The cartridge profile accepts standard identify, poll and accessory
commands for the controller channels and the EEPROM commands on channel 4.
TX bit 7 also skips execution of an individual handshake. Its packet still
occupies one channel and the declared byte ranges using the low six bits of
each length. The skipped handshake retains RX flags and reply bytes and
has no peripheral effects. A direct TX flag edit takes effect on the
next RD64B. See [N64brew PIF-NUS rev. 5759](https://n64brew.dev/wiki/PIF-NUS?oldid=5759) and
the [pinned ares PIF execute order](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp).

#### Controller replies and accessory changes

A connected controller returns `05 00 02` on Info without a Controller Pak.
Reset/Info (`ff` in the payload) returns the same device status and
makes the held stick position neutral at RD64B issue. A poll samples the
held buttons and stick displacement from that origin at RD64B issue.
It returns the requested prefix of the four-byte wire reply. For a longer
receive, the PIF writes all four bytes, sets RX timeout bit 6 and leaves
the remaining receive bytes unchanged. An absent controller still sets
bit 7 instead. See [the standard controller reply](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942),
[PIF receive timeout](https://n64brew.dev/wiki/PIF-NUS?oldid=5759#Joybus_frame_(controller_and_EEPROM_communication))
and the SM5 [byte receive loop](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L683-L703)
and [error handling](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L445-L460).
A displacement outside the signed wire byte goes around, so 137 below the
origin reads as `77`. Nintendo's patents
[US 6,264,558](https://patents.google.com/patent/US6264558B1/en) and
[US 6,001,015](https://patents.google.com/patent/US6001015A/en) say that the
controller sends eight bits from each of its X and Y counters, which count
the stick's pulses up and down since Reset. They describe no limit. That it
goes around is an inference from this, not a measurement
([#2030](https://github.com/boburning/pinch64/issues/2030)).
A nonzero origin adds `JORI`, a zero
byte, and the signed X and Y bytes after the Controller Pak fields in
the cartridge fingerprint. `Machine::set_cartridge_controller` connects,
updates or removes a standard controller in any of the four ports at
finished tick boundaries. Each one has its own held input, origin,
address-error status and Pak slot. Port 1 starts connected. The cartridge
fingerprint adds `JOFF` and a zero byte when it is unplugged.
`Machine::set_extra_pak` inserts, replaces or removes
an `Accessory` (a Controller, Rumble or Transfer Pak, modelled as port 1's) in
a port's slot at the same boundaries. An inserted accessory reports its
insertion on the next status request. The slot keeps its accessory while
the port is empty, as a Pak stays in an unplugged controller, and it
answers only through a connected controller. Connecting or disconnecting a
port's controller cycles its power: the slot's accessory reports its
insertion again and a Rumble Pak's motor stops, as ares does in its
gamepad's `connect` and `disconnect`. `extra_controller_pak` and
`extra_rumble_motor` observe the slots. Each filled slot appends `JPAK`, a zero
byte, its API index and the accessory's port-1 encoding (the insertion
latch and 32 KiB, or the `JRMB` fields) to the fingerprint, after any
`JCFR`, `JPRD`, `SR4B`, `SUPH`, `JPBT` and `JCHL`. A poll of any connected port sets
the controller sample time. A newly connected controller starts with a
zero origin, as port 1 does at power-on; hardware latches the stick
position when a controller powers up. Each connected port after port 1 appends `JPRT`,
a zero byte, its API index (1–3 for ports 2–4), its four-byte wire input,
its origin and its address-error flag to the fingerprint, so states with
only port 1 keep their digest. A configure that parsed when its write
issued can stop parsing at commit if a controller was connected in
between. The next RD64B then takes a precise unsupported exit, and the
state appends `JCFR` and a zero byte until the next configure. A
controller connected after the configure committed is checked when the
RD64B checks each prepared packet's command, with the same exit.
A 6105/7105 boot, which answers the PIF challenge, appends `JCHL` and
a zero byte. Other boots keep their digest.

For manual changes during play, `CartridgeSession::change_pak` accepts
one removal or insertion on any of the four ports between requests.
It refuses a halted session, an unfinished tick, a pending SI DMA or direct
PIF write, an occupied insertion, an empty removal or a Transfer Pak.
Removal returns the outgoing Controller Pak bytes. The adapter must preserve
progress and stop host vibration. Run the guest with the slot empty to
observe removal before a separate insertion. Polls then observe the new
insertion latch followed by ordinary access. A change does not reset the
machine or advance guest time.

The empty controller channels and a cartridge with no modeled serial
peripheral set RX bit 7 and retain the prepared response bytes for any
well-formed handshake that requests a reply. Its command byte does not require a
modeled device. The controller sample, wire response and DMA progress are
represented in the cartridge SI state.

Command `1d` with 11 bytes sent and one requested is the PixelFX N64 Game ID,
which [libdragon](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/joybus/joybus_commands.h)
sends to port 1 for a video mod that only listens. A controller gives it no
response either. This rests on the command being fire and forget, not on a
controller capture. Other unknown controller commands stop.

The one-byte PIF line-reset escape `fd` occupies the selected channel and
advances to the next one. It has no reply header or data. The prepared
layout records it through SI transfer and restore. TX bit 6 requests the
same line reset in a counted packet when bit 7 is clear. Configure advances
by both low-six-bit lengths and keeps the packet offset. RD64B tests the
live TX flags at that offset before reading the receive count. A counted
reset leaves the RX flags and reply bytes intact, sends no command and
does not sample input. Clearing bit 6 allows a later read to use the same
offset without configuring again. See the SM5 [channel transfer](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L641-L658)
and [send-count check](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L734-L755).
The reference models the frame and RD64B completion. Wire pulse duration,
device-specific reset effects and send-only transfers to connected
devices remain uncovered. On an empty controller port a send-only
packet clears both RX flags and leaves the next packet intact. This
assumes successful transmission. The [SM5 transfer loop](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L658-L705)
skips receive-error polling for a zero count. [ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp#L131-L181)
sets bit 7 even then. The firmware model is the basis here, pending
a console measurement.
See the [pinned SM5 parser](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L768-L830)
and [pinned ares channel preparation](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp#L98-L106).
[Nintendo osContReset](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osContReset.html) ·
[N64brew Joybus rev. 5942](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942).
[Pinned PIF firmware error handler](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L445-L460) ·
[Pinned PIF execution path](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp#L125-L179) ·
[Pinned controller poll](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/controller/gamepad/gamepad.cpp#L188-L202)

#### Controller Pak

`load_cartridge_test_program_with_controller_pak` attaches one 32 KiB
Controller Pak to port 1 using caller-owned raw bytes. It preserves the
cartridge's declared save type. The first identify returns `05 00 03`
and clears the insertion latch. Later identifies return `05 00 01`.
Accessory commands `02` and `03` read and write a 32-byte aligned block
using a CRC5-protected address and a CRC8 reply. An absent or unrecognized
accessory, or invalid address CRC, returns a complemented data CRC. Reads in
those cases return zero data and writes leave storage alone. A valid address
above the single SRAM bank reads as zero and ignores writes with the ordinary
CRC. Identify reports a bad address CRC in the previous controller command
using status bit 2. A skipped PIF handshake leaves that status alone.
Writes update the Pak at RD64B issue.

A controller also accepts a write of 1–31 data bytes. The reply follows
the transmitted prefix. It is zero, or 0xff when the accessory is absent,
still awaiting identification or addressed with a bad CRC. A Controller
Pak changes only the transmitted bytes of the addressed block. This follows
the [ares controller model](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/controller/gamepad/gamepad.cpp#L264-L348).
Short writes have no console measurement here and retain the fallback
timing below.

On the timed path, a frame whose only active channel is one accessory
read (`02`, 3/33 bytes) or write (`03`, 35/1 bytes) to a connected
controller completes 132,000 CPU ticks (66,000 Count) after RD64B issue
and publishes its reply atomically. These uploads reserve no preparation.
The estimate adds the 31 bytes such a block moves beyond a one-port READ
to that READ's 19,500 Count service, at the nominal
[4 µs Joybus bit](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942):
19,500 + 31 × 8 × 4 µs × 46.875 MHz = 66,000 Count, or 1.41 ms. A write
sends at the rate a read receives, which only read measurements support.

In [Accu64's larger-reply sweep](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/si.md#L277-L316),
a console looping Pak READ on P1 at the 4 µs cell took 1.58 ms per
request, including CPU validation. Its
[pulse-limit loop](https://github.com/rcombs/Accu64/blob/1feb217990a6db52aa145f0bcf7647f16bc00af0/docs/si.md#L228-L232)
took 0.46 ms per four-byte READ against the model's 0.42 ms. The Pak
loop's residual (0.17 ms) is larger and unexplained, so the model may be
up to about 10% short. The sweep's 60-byte reply row gives 30 µs per
added byte against Pak READ and 33 µs against the READ loop, bracketing
the nominal 32. With a new WR64B per request the
Pak loop took 1.81 ms. Upload and preparation together therefore cost
about 0.23 ms, against the model's 0.05 ms upload. That sum is not
decomposed, so preparation stays unmodelled. A Teensy answered the
protocol in these runs, so a Controller Pak's own latency is not
measured. Other packet mixes and an absent controller keep the two-tick
fallback, although an absent port would also spend time on the wire.

`cartridge_controller_pak` exposes
committed bytes for a subsequent launch. Ports 2–4 have their own slots,
described with the controller ports above. Formatting, accessories
other than the Rumble Pak below, and adapter persistence are outside this
profile.

#### Rumble Pak

`load_cartridge_test_program_with_rumble_pak` and
`start_cartridge_ipl3_with_rumble_pak` put a Rumble Pak in port 1 instead. It
has the same insertion latch, address CRC and data CRC replies, but no memory.
Reads of blocks 0x8000 through 0x8fe0 return 0x80, its identifier, and other
reads return zero, as in Mupen64Plus (ares returns the motor state from
0x9000). A write at 0xc000 or above sets the motor from bit 0 of
the first data byte; other writes are ignored. Guests write 32 equal bytes:
libultra `osMotorInit` writes 0xfe and then 0x80 to 0x8000, requiring byte 31
to read back as other than 0xfe and then as 0x80, and `osMotorStart` and
`osMotorStop` write 1 or 0 to 0xc000. libdragon also fails its Controller Pak
label check first, since label writes are ignored. Only 0x8000 and 0xc000
and 32 equal bytes of 0 or 1 are backed by those libraries. The identifier
window follows ares and Mupen64Plus, which agree on it, and the motor window
and bit follow ares (Mupen64Plus decodes only 0xc000, from the last byte), so
the rest is a modelling choice. libultra `osPfsInitPak` finds no valid ID
block in the zero reads and reports the Pak as unusable.
`cartridge_rumble_motor` reports the motor. The cartridge fingerprint encodes
no Controller Pak for a Rumble Pak and appends `JRMB`, a zero byte, the
insertion latch and the motor after any `JORI` fields, so states without a
Rumble Pak keep their encoding. A restore brings back the motor state; a reset
starts it stopped. Host vibration belongs to the adapters, which stop it at
reset, unload, deinit and a guest halt. The libretro core drives it (its
README); the desktop does not yet.
See [libreultra motor.c](https://github.com/n64decomp/libreultra/blob/1aca5c13ca041cef86f8dc194b727361dad9c09b/src/io/motor.c)
and libdragon `src/joybus/joypad_accessory.c`.
See [N64brew Joybus rev. 5942](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942),
[pinned libdragon CRC tables](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/joybus/joybus_accessory.c),
and the [pinned ares controller](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/controller/gamepad/gamepad.cpp).
A programmed read can request a prefix of the 32-byte block. It appends
the CRC only when the receive length includes byte 33. See the
[pinned ares accessory command](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/controller/gamepad/gamepad.cpp#L202-L261).

#### Transfer Pak

`Accessory::TransferPak`, `load_cartridge_test_program_with_transfer_pak` and
`start_cartridge_ipl3_with_transfer_pak` put a Transfer Pak in a slot, empty or
holding a `GameBoyCartridge`. The Pak starts unpowered and has the same
insertion latch and CRC replies. Its power (0x8000, 0x84 on, 0xFE off), bank
(0xA000), status and access-mode (0xB000) registers and its 16 KiB cartridge
window (0xC000–0xFFFF) are libdragon's `tpak.c`; the finer register effects
follow ares and are listed, with where Mupen64Plus differs and Pinch64's own
choices, in `m1/si/transfer_pak.rs`. Plugging its controller in or out powers
the Pak down, as Mupen64Plus does. `GameBoyCartridge::new` validates the ROM
header and size and takes battery-backed RAM as its save. ROM-only, MBC1,
MBC2, MBC3, MBC5 and the Game Boy Camera's controller follow Pan Docs; other
mappers are refused for now. The camera's ROM and RAM banks, RAM write enable
and register select are modeled, with A000 keeping its low three bits and the
other registers reading zero. Its sensor is not. Real hardware finishes a
capture after Pan Docs' cycle count and writes the image into RAM bank 0,
which is battery-backed and so the user's save; finishing here would invent
that image. So a capture the guest starts never finishes: A000 bit 0 stays
set and RAM reads zero until the guest clears the bit or the cartridge resets
(`GameBoyCartridge::camera_capturing`). Pan Docs says camera RAM is written
only while the cartridge's PHI pin is high; whether the Transfer Pak drives it
is unverified, and the model accepts writes after `0x0A`. Saved photos, which
live in its battery-backed RAM, are readable (#407). The MBC3 timer counts
guest time, one second per 93,750,000 guest ticks, so replays read the same
times; its rules and Pinch64's choices for undocumented details are in
`m1/si/game_boy_clock.rs`. `with_clock` sets its counters, `clock_at` reads them
at a machine time, and the timer counts from the guest time at which the
cartridge is inserted. The host settles it before a reset copies the cartridge,
so a reset keeps the counted time; time that passed outside the guest is the
adapter's correction to make. A copy taken out of a machine needs `settle_clock`
before it is inserted again. Inserting a cartridge starts its mapper at
power-on, and entering access mode resets it, as ares does; RAM keeps its
contents. `cartridge_transfer_pak` and `extra_transfer_pak` observe the Pak and
its cartridge, whose `save` the adapter stores. A Transfer Pak appends `JTPK`, a
zero byte, the insertion latch, its power, access, bank and reset-state bytes, a
cartridge-presence byte and the cartridge (ROM SHA-256, mapper, battery, rumble,
mapper registers, RAM length and bytes, and a timer flag with any timer state)
where a Rumble Pak appends `JRMB`. The host's `Accessory::TransferPak` mounts it
in any port and a reset keeps it with its RAM. `pinch64_host::game_boy_save`
reads and writes an adapter's Game Boy save file: the RAM, then for an MBC3
timer the 48-byte clock footer that BGB, VBA-M and SameBoy share (a 44-byte
footer or RAM alone is also read). Reading ignores the footer's latched copy and
write time, so wall time between sessions does not advance the clock and replays
stay deterministic. A [movie restart](TESTING.md#movies) also retains the
fractional second and last latch, so its separate starting copy stores the
actual latch and its start line names the guest ticks into the second.
`CartridgeSession::game_boy_save_file` gives a mounted
cartridge's file at the machine's current time. The desktop adapter's
`--transfer-pak` and `--port-transfer-pak` options and the `transfer` part of a
recording's start line are described in its README. The libretro adapter's "N64
Transfer Pak" subsystem puts a Game Boy cartridge in controller 1 and exposes
its save file as subsystem memory for the frontend to persist; see its README.
See #398 for the remaining slices.

#### Direct PIF RAM access

Aligned uncached CPU word accesses use PIF RAM at `0x1FC007C0–0x1FC007FF`.
The PIF region `0x1FC00000–0x1FCFFFFF` mirrors this window using the low 11
address bits. Uncached byte and halfword loads through SI read an aligned
word and select big-endian lanes using the original address. This applies
to committed PIF RAM and the supplied bootstrap ROM word path. SI aligns
to a word boundary before fetching, while PI starts its external read at
a halfword boundary. See the
[physical memory map](https://n64brew.dev/wiki/Memory_Map?oldid=5763#Physical_Memory_Map_accesses).
A settled PIF RAM word load takes a nominal 1,000 Count, or 2,000 CPU
ticks including issue. Accu64 measured
[idle LW intervals](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L493-L521)
of 979–1,051 Count across two NTSC SummerCart64 boots. A
[second sequence](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L544-L570)
saw 979–1,042 Count for settled reads. The same service time applies
after waiting for an active DMA and to narrow loads through the word
path. These are extrapolations. Recent WR64B uploads hold reads as
described above. The model omits the dependence on the opening sequence.
SI register word reads use the RCP register service above; supplied
PIF ROM reads keep the base cost.

A direct read returns PIF RAM bytes without running Joybus, sampling input
or raising a new SI interrupt. In the timed profile a posted PIF RAM
store (WR4B) occupies SI for a nominal 1,100 Count (2,200 CPU ticks)
from issue. A direct RAM load starts its own service no earlier than
2,048 Count after the accepted store, even for a different word. It takes
the eventual value at issue while the store still commits and raises SI
on the ordinary device tick. Direct-load diagnostics and locked ROM
stores retain the two-tick WR4B interval.

The [Accu64 return measurements](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L493-L521)
show a 1,222–1,340 Count LW at the +1,792 opening with SI already idle,
and 980–1,001 at +2,048. The nominal hold puts a load issued at +1,796
at 1,252 Count. This approximates the transition between measured openings.
Acknowledging SI leaves the hold in force. A later accepted RAM store
renews it. An overlapping DMA and the
hold delay the load until the later deadline. These ordering choices
are extrapolations. The hold itself does not assert busy, block DMA or
raise an interrupt. A later upload extends it to the upload's hold.
Snapshots preserve the hold until expiry. While
pending, it adds `SR4B`, a zero byte and the big-endian u64 release tick
to the cartridge fingerprint after any `JPRD` and before any `SUPH`,
`JPBT` or `JCHL`.

[Accu64 direct stores](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L405-L429)
preserved the first value against an adjacent store and accepted a later
store after idle and ACK. The nominal duration places simultaneous idle
and IRQ inside the +1,060 to +1,171 Count
[status-only observations](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L569-L586).
Other openings show separate IRQ and idle or longer intervals.
Applying one deadline to all RAM words, narrow stores and boot commands
is provisional. Immediate neighbor address redirection remains unmodeled
([control-word observations](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L596-L635)).

WR4B has no RDRAM cursor. In the timed profile SI_DRAM_ADDR can
change during WR4B. An overlapping RD64B or WR64B sets DMA_ERROR
without starting another transfer or reserving RAM, following
[Mupen64Plus WR4B](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/pif/pif.c#L315-L332)
and the DMA admission rule above. This overlap remains provisional.
[ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/si/io.cpp#L58-L115)
accepts the DMA. Revisit on a console measurement of register writes
during WR4B.

See the
[Serial Interface ordering](https://n64brew.dev/wiki/Serial_Interface?oldid=5663#Mapped_PIF-ROM_and_PIF-RAM)
and [pinned PIF RAM probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/pif_memory/mod.rs).
Uncached SB and SH to the cartridge PIF window also issue WR4B. The low
32 bits of the source are shifted into the addressed lane before SI sends
the whole word. For a RAM destination, the PIF replaces all four bytes.
For example, storing `0x12345678` with SB at lane 1 presents
`0x56780000` as the new word. See the
[pinned ares RCP lane mapping](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/memory/io.hpp).
While pending, SI_STATUS reports both
DMA_BUSY and IO_BUSY and a second direct PIF write is ignored. Completion
commits the word and raises the same SI interrupt as a DMA completion.
A store to the locked PIF ROM portion of the window also keeps SI busy
until completion and raises SI. There are no PIF RAM contents to commit
for that store. The independent PI latch starts with the cartridge write,
as observed by the [pinned PIO isolation probe](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cart_memory/write.rs#L172-L206).

#### PIF layout and command execution

The cartridge profile tracks which of the initial PIF RAM words were
written. A complete DMA write initializes all of them. Direct reads
before that point can see individually initialized words. A write to
the last word can set control bit 0 to parse a complete, supported frame.
The PIF clears the bit on completion and remembers the packet ranges.
A WR64B with a control byte without bit 0 transfers raw data and preserves any
configured ranges. Without a configured layout, RD64B returns the
initialized 64 bytes unchanged, without sampling input or advancing a
save command.

With a layout, RD64B follows the SM5 firmware. The PIF keeps each
channel's start offset and its skip or line-reset status from the last
parse. Each read takes the TX and RX lengths again from the bytes now at
those offsets. Bytes elsewhere in PIF RAM, including at channels the
parse skipped, do not change what runs. At a prepared offset:

- TX bit 7 skips the channel at execution. Otherwise bit 6 resets the line.
- A `00 00` header sends and receives nothing and leaves PIF RAM as
  written. A rewrite of all zeros therefore reads back unchanged and
  samples no input.
- Other lengths run as a packet of that size when the cartridge
  profile supports its command.

The modeled RD64B stops before effects on the shapes left unqualified:

- a receive length with no transmitted command;
- a packet that would reach the control byte or wrap past PIF RAM;
- a packet that overlaps another prepared one.

See the pinned SM5 cmodel's
[transfer](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/cmodel.c#L624-L762)
and the pinned
[ares `joyRun`](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/pif/hle.cpp#L120-L180).
Both keep the parsed offsets. For a `00 00` header, ares passes an unset
command byte to the device, so it gives no independent expectation for
that header.
A direct PIF RAM load behind a timed cartridge RD64B waits for the serial
bus. The [Nintendo PIF description](https://patents.justia.com/patent/6383079)
(figures 5A–5B and 7–8) puts controller results in PIF RAM before the
64-byte reply. The [SM5 read handler](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/pif.sm5.asm#L385-L400)
distinguishes direct reads from Joybus transfers and
[releases the reply after processing the channels](https://github.com/GenericHeroGuy/pif-sm5-rom/blob/69dfe40baeb806271e55a3bb69733ce08b1390c3/pif.sm5.asm#L840-L896).
We model the blocking direct read as following that reply on the same
channel. Under the CPU stall convention the load retires with the latched
word and owes the remaining time through the last beat in addition to its
normal access cost. For atomic replies the transfer deadline itself ends
the wait. An EEPROM WRITE returns its latched acceptance byte without
waiting for any later programming deadline or issuing a second command.
Both the RDRAM publication schedule and the SI interrupt retain their
original deadlines. Untimed diagnostics still reject overlapping loads.
This is a provisional ordering model. The RCP arbitration and exact wait
have not been measured on a console. The pinned
[ares comparison](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/si/io.cpp#L1-L9)
checks IO busy on direct reads without waiting for DMA busy.

A direct PIF RAM load behind a timed WR64B follows the same CPU stall
convention. It sees the uploaded word, including the ordinary control-bit
completion effects, without committing the upload early or running Joybus.
See [SI mapped reads behind writes](https://n64brew.dev/wiki/Serial_Interface?oldid=5663#Mapped_PIF-ROM_and_PIF-RAM).
Extending this ordering to uploads and waiting to the modeled busy-clear
deadline are provisional.

Reads during other pending transfers, other DMA overlaps, other control commands,
locked ROM readback, and physical serial timing remain uncovered. See
[N64brew PIF-NUS rev. 5759](https://n64brew.dev/wiki/PIF-NUS?oldid=5759) and
[N64brew SI rev. 5663](https://n64brew.dev/wiki/Serial_Interface?oldid=5663).

#### EEPROM selection and commands

The cartridge profile selects EEPROM when the normalized homebrew header
has `ED` at ROM offsets `0x3C–0x3D` and the high nibble at `0x3F` is 1
for 4 Kibits or 2 for 16 Kibits. This applies to direct entry and the
authenticated NTSC/PAL/PAL-M IPL3 handoffs in any supported byte order. New
storage begins with 512 or 2,048 bytes of `ff`. Unrecognized save declarations
and ordinary headers without a recognized retail ID (below) keep the generic
cartridge path. The explicit
`load_cartridge_test_program_with_eeprom` and
`load_cartridge_test_program_with_eeprom_16k` entries take caller-owned
bytes for the respective devices and take precedence over a different
header declaration.

Retail headers do not declare their save chip. Without an `ED`
declaration, the three-character game ID at `0x3b` selects the board's
4-Kibit or 16-Kibit EEPROM, 32-KiB or 96-KiB SRAM, or FlashRAM from the
retail board table in `save_boards.rs`. Kirby 64 uses its region and
revision, and five other IDs use the Japanese region code, as in the source.
Unknown IDs keep the generic path with no save chip.
The facts come from [pinned ares](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L292-L749)
under its ISC notice. Pinch64 selects MX29L1100 for the eight explicit
assignments NAF, NCC, NCK, NJF, NM6, NPF, NPN and NZS. The other listed
FlashRAM boards retain the Matsushita model where the source says Unknown.
This mapping infers hardware from the header. The cold path still
authenticates IPL3 and preserves the whole image identity. The guest SI
probe uses the redistributable IPL3 fixture with the identifying header
fields of North American Super Mario 64.

Channel 4 supports EEPROM identify, reset identify, block read and block
write. Blocks are eight bytes. The 4-Kibit device ignores
the two high block-address bits, and the 16-Kibit device uses all eight.
Identify returns `00 80 ss` for 4 Kibits or `00 c0 ss` for 16 Kibits, with
bit 7 of `ss` set while a write is pending. A new write returns `00` when
accepted or `80` while busy. Busy reads return eight `ff` bytes as in
the pinned ares comparator. For these EEPROM commands a shorter nonzero
receive takes the requested prefix. If the count exceeds the reply length
(three bytes for identify, eight for read, one for write), the PIF writes
the reply, sets receive timeout bit 6 and leaves the unread tail in place.
A timeout after the write status does not undo programming or replace an
already pending write. This covers the nine-byte read request used
by libdragon's EEPROM reader. See [Joybus command 0x04](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942#0x04_-_Read_EEPROM_Block),
[PIF receive timeout](https://n64brew.dev/wiki/PIF-NUS?oldid=5759#Joybus_frame_(controller_and_EEPROM_communication))
and [the pinned libdragon request](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/joybus/joybus_commands.h#L262-L285).

#### Real-time clock

Real-time clock commands `06` status (one byte sent, three received), `07`
block read (two sent, nine received) and `08` block write (ten sent, one
received) reach channel 4 too, because games probe for a clock. Without a
clock the PIF sets receive bit 7 and leaves the receive bytes
in place, as the [pinned ares cartridge Joybus](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/joybus.cpp#L54-L83)
does without a clock. The frame is accepted, and EEPROM state does not change.

An ED homebrew header with bit 0 of byte `0x3F` set declares a cartridge
clock, as libdragon's
[`ed64romconfig --rtc`](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/tools/ed64romconfig.c#L303-L308)
writes it. Retail headers declare nothing, so only the board of game ID
`NAF` (Dōbutsu no Mori), the one clock board in the pinned
[ares retail table](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp#L460),
gets a clock beside its FlashRAM. The clock shares channel 4 with any declared EEPROM and answers
only the three commands above, with those lengths. A clock command with
other lengths stops precisely before any effect. With no EEPROM, other
channel 4 commands get no response, as for an absent device. Replies
follow the [pinned ares clock](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/rtc.cpp)
and the [libdragon RTC driver](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/rtc.c):

- Status replies `00 10` and a status byte, `80` while stopped and `00` while running.
- A read replies with the eight-byte block, then the status byte.
- A write replies with the status byte after the write.
- Block 0 starts with the big-endian control word, followed by six
  calibration bytes kept as written. Control bit 2 stops the clock. Bits 8
  and 9 make writes to blocks 1 and 2 have no effect. libdragon writes
  `0004` before it sets the time and `0300` after it.
- Block 1 is kept as written.
- Block 2 holds BCD seconds, minutes, hours with bit 7 set, day of month,
  day of week (0 is Sunday) and month (1–12). Then come the years since 1900
  as two BCD bytes, low digits first. Both references count from 1900.
- A read or write of block 3 stops precisely before any effect. ares maps
  that block onto its own host timestamp.

The clock counts guest time while running, one second per 93,750,000
ticks, so replays read the same times. As in ares, every block 0 write
starts a new second, so stopping drops the partial second, while a block 2
write keeps it. The locks come from the stored control word. Counting sets
hour bit 7, but only when a whole second passes. A block 2 that is not a
valid Gregorian date and time holds until a valid one is written. ares
instead applies the leap rule to the years since 1900, which makes 2000 a
common year. After 11899 the years wrap to 1900. These choices have no
hardware source. A new machine starts at the running, unlocked
2000-01-01 00:00:00 Saturday. `Machine::set_cartridge_clock` and
`Machine::cartridge_clock` let the host seed, observe and correct the
battery-backed state; like other host input, a set is refused inside a
tick whose host-rendered RDP submission has not finished. A host session
reset keeps the counted state. `pinch64_host::cartridge_clock` reads and
writes a 32-byte clock file in the pinned ares `save.rtc` layout: the
three blocks, then the big-endian Unix time of the write, all ones if never
written. Its wall-clock policy applies once, before the guest runs: a new
clock, or one never written, starts at the host's local time, and a written
clock counts on by the whole seconds of wall time since its write, as in
ares. Unlike ares, which counts and restarts every loaded clock at power, a
clock whose stored control word stops it neither counts nor runs, and its
locks stay. An all-ones control block, as ares leaves one the guest never
wrote, mounts as zero; a guest-written all-ones block cannot be told apart
and mounts the same way, its calibration bytes reading back as zero.
Without a wall clock, for repeatable runs, a new
clock starts at the default and a file's clock does not count on. Unlike the
Game Boy MBC3 file above, which deliberately keeps guest time between
sessions, this clock counts powered-off time, because keeping real time
across power cycles is its purpose (#404). The correction is a one-time
input to the initial state, never to device ordering, so a recording or
replay must start from the mounted state or mount without a wall clock. The
ares layout has no version field; the format is that fixed layout.
`CartridgeSession::cartridge_clock_file` gives the file at the current guest
time, and `WallClock::now` reads the host's local time through jiff. The
desktop adapter keeps the file with `--clock`, and the libretro core
exposes it as `RETRO_MEMORY_RTC` for the frontend's `.rtc` file and mounts
it before the first field. The standalone player keeps
`saves/<image SHA-256>.rtc` in its profile. It writes when the file is
missing, when control or block 1 changes and when the session ends.
While the session is open, Pause can show a clock failure (bit 5) and
its file. Play can continue after a clock write failure. The player
retries the initial write and unsaved clock settings during play. Ending
normally also attempts the time write. Copying and ending skips that
attempt. A final failure can appear only on standard error. At startup a
failure to lock or read the clock file can prevent opening the game.
A wrong-length file stays unused in the player. The desktop adapter refuses one.

A recording's boot start names the clock's blocks (`clock HEX`). When a
reset carries a partial second, `ticks N` follows the blocks with the
elapsed guest ticks. Omitting it means zero, as in older recordings. A
replay in the desktop adapter or `pinch64 cartridge run` boots that state
instead of one corrected for the time now. `cartridge run` itself starts a
clock at the default, in guest time only. Command timing is not
classified, so these frames keep the generic two-tick SI completion.

#### EEPROM write timing and persistence

An accepted write latches its block and data. By default it commits 562,500 nominal
CPU ticks after the initiating read DMA, using the documented 6 ms upper
bound at 93.75 MHz. EEPROM programming and SI DMA completion are separate
events in this mode.

At cold boot a caller may explicitly select
[buffered writes for homebrew](https://github.com/boburning/pinch64/issues/27#issuecomment-7679948035).
This requires an ED declaration of 4 or 16 Kibits of EEPROM. Neither capacity
selects the mode automatically. The same pending operation commits all eight
bytes at the SI read reply deadline. The next transaction sees a ready chip.
Reset keeps the selection and only the committed bytes. Snapshots include the
mode and any pending write. A session refuses a snapshot from the other mode.
Raw saves have the same layout in both modes and cannot recover missed writes.

The [SummerCart64 SI implementation](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_si.sv#L321-L350)
stores the payload and [replies ready](https://github.com/Polprzewodnikowy/SummerCart64/blob/a1e7996d2cbece686820a5c785029c68514f17b0/fw/rtl/n64/n64_si.sv#L433-L451).
[Accu64's SC64 and X7 observations](https://github.com/rcombs/Accu64/blob/d3a4e9e2ee9a00ea1154df95b0a03bf6633eb371/docs/qualification/si.md#L148-L191)
bound readiness at the first poll. The atomic commit at reply is a model for
complete transactions. The exact hardware commit time remains unmeasured.

`cartridge_eeprom_bytes` exposes committed contents for the caller
to keep and supply at the next launch. `cartridge_eeprom` returns the
fixed 512-byte view when a 4-Kibit device is active. The cartridge
fingerprint appends an SI presence byte after RI. With SI present, the
diagnostic SI field order is followed by a flag for awaiting boot termination,
the initialized-word mask (BE u16),
a layout presence byte and, when present, five entries in channel order.
Each entry is a start/end byte pair, `ff ff` for a skipped channel, or
`ff fe` for a line-reset escape. A direct-write presence byte
precedes its deadline (BE u64), byte offset and four data bytes when pending.
A pending write to locked ROM uses offset `ff` and four zero bytes because
it has no RAM destination. An EEPROM presence byte follows.
An attached EEPROM appends a byte for capacity and mode (0 for 4 Kibits or
1 for 16 Kibits, with bit 1 set for buffered writes),
the complete EEPROM bytes, a pending-write flag, and, when pending, the
deadline (BE u64), block index (one byte) and eight bytes of latched data.
A clock then appends `JRTC` and a zero byte, its three blocks (24 bytes),
the guest ticks toward its next second and the guest time its state was
last brought to (BE u64 each). Without a clock nothing is appended.
A byte records a controller address checksum error, followed by the
Controller Pak presence byte. When present, an insertion-latch byte precedes
all 32 KiB of raw SRAM in address order.
The M1 snapshot uses its existing format.
Physical serial timing, live PIF/CIC, retail gameplay and host save-file
policy are outside these tests. See the
[homebrew header](https://n64brew.dev/wiki/ROM_Header?oldid=5943),
[libdragon header writer](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/tools/ed64romconfig.c),
[Mupen64Plus blank EEPROM](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/device/cart/eeprom.c),
[Joybus commands](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942),
[PIF phase ordering](https://n64brew.dev/wiki/PIF-NUS?oldid=5759),
[SI registers](https://n64brew.dev/wiki/Serial_Interface?oldid=5663) and
[pinned ares EEPROM device](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cartridge/joybus.cpp).

### Voice Recognition Unit

The host can plug a virtual Voice Recognition Unit into port 2, 3 or 4 in
place of a controller (`Machine::attach_voice_unit`). The port then takes no
controller and its Pak slot no accessory. No capture or public specification
describes the unit, so the model takes its packets and fields from what
ultralib's `src/voice` functions send and check, and qualifies only those.
The unit answers Info and reset with type `00 01` and status 0 (reset also
empties it; a line reset changes nothing), gives the four-port controller
READ no response, as an empty port does, and accepts READ36 (`09`), WRITE20
(`0A`), READ2 (`0B`) and WRITE4 (`0C`) at address 0 and SWRITE (`0D`) with a
valid address-style check byte. WRITE4 must carry one of the five commands
the library writes: init, clear dictionary for N words, start, result and
stop. Any other voice command, length, address or check byte is unsupported.
WRITE4 and WRITE20 echo the variable-length data CRC (generator `0x85`, the
Controller Pak data CRC), READ2 and READ36 end with it, and SWRITE replies
0, its error bit clear.

WRITE20 data accumulates until READ2, which loads it: little-endian
halfwords, leading zeros, then marker 3 and a zero halfword before a word's
nonzero halfwords and a final zero halfword, or marker 4 before a mask
pattern. A word past the cleared capacity reports error 1 (memory full) and
any other block error 2 (bad word); the library shifts these into
`__osVoiceCheckResult`'s high byte. ultralib's `osVoiceSetWord` layout and
the English retail title's longer phonetic entries both load. The mask is
kept but does not filter answers.

Init and start make the unit listen (status 1); an English retail title
polls for a result after init without sending start and reports the unit
missing if init leaves it ready. The host's `Machine::say` gives it a word
index or no match, which sets status 7 until the guest's result command
(status 0). READ36 then returns the answer in the layout
`osVoiceGetReadData` decodes, with fixed nominal level, signal-to-noise and
duration values and no warnings, and the unit listens again. Stop makes it
ready; init, start, stop and reset all drop anything heard and not yet read.
`Machine::voice_outcomes` counts the utterances the guest read and those
dropped, so a host can tell which happened. A lone voice transfer takes the
settled one-port READ service plus 1,500 Count per further byte on the wire,
as the Pak block estimate does. The unit is part of the snapshot and the
cartridge fingerprint (`JVRU`, its port, then its state), and a restore
requires it in the same port. It has no microphone; the recognized word is
host input applied between requests. A movie records the unit's port and
each utterance with the request it was said before, so a replay says the
same words at the same requests ([movies](TESTING.md#movies)).

### N64 Mouse

The host can plug a virtual N64 Mouse (NUS-017) into any controller port
in place of a controller (`Machine::attach_mouse`). The port then takes no
controller and its Pak slot no accessory. libdragon's `joybus.h` and
`joypad.c` identify the mouse by Info type `02 00` and read it with the
controller READ, whose stick bytes report "the relative value since it was
last read", with only A and B. ares `n64/controller/mouse` is the
comparator for the rest. Info and reset answer `02 00 02` (no accessory),
READ returns the held buttons (A left, B right, other bits clear) and the
X and Y motion as signed bytes, positive to the right and upward, and Pak
commands get no response. READ takes the four-port poll's controller
service time. No capture shows how the mouse sums motion between reads, so
these are model choices: the host's `Machine::move_mouse` adds motion
between requests, each axis saturating at a signed byte, and READ (even one
that receives only the buttons) and reset clear it. Pak commands to the
mouse take the timing of an empty port's. Attaching the mouse unplugs the
port's controller; a reset that puts an accessory in port 1 brings that
controller back in place of a mouse there. The mouse is part of the
snapshot and the cartridge fingerprint (`JMOU`, its port, its buttons and
unread motion), and a restore requires it in the same port. Headless
movies name its port in a `mouse` line ([movies](TESTING.md#movies));
traces do not record it.

### Bio Sensor

The host can put a SETA Bio Sensor in any controller's Pak slot
(`Accessory::BioSensor { beats_per_minute }`). Raphnet measured the game
that uses it reading 32-byte blocks from `0xc000` at a constant interval,
without writes, and every byte reading `0x00` during a pulse and `0x03`
between pulses. Its sample shows only uniform blocks; what a block read
across an edge returns is unmeasured. The model answers Pak
reads from `0xc000` and above with 32 bytes of `0x00` or `0x03` and a
normal data CRC, other blocks with zeros, and ignores writes. ares answers
`0x81` from `0x8000`; no measurement shows a probe there, so this model
does not. The pulse is synthetic and runs on guest time, so runs are
deterministic: a beat starts every `60 / beats_per_minute` seconds from
the sensor's insertion (power-on, or a later insertion) and lasts 200 ms,
as ares chooses, or half the period when that is shorter. Zero beats per
minute never beats. A block reads at one instant, so it never mixes the two
values. The width, the phase and the edge are model choices until a
capture measures a real unit. The sensor is part of the snapshot and the
cartridge fingerprint (`JBIO`, insertion report, rate and insertion time),
a restore requires the same rate in the same slot, and a console reset
inserts it again at the new power-on. Headless movies name it in a
`bio-sensor` line ([movies](TESTING.md#movies)); traces do not record it.

### Snap Station

The host can plug a Pokémon Snap Station's console link into controller
port 4 (`Accessory::SnapStation { step, photos_shown }`). The model follows
James Chambers' 2021 [protocol write-up](https://jamchamb.github.io/2021/08/17/snap-station.html) and his Project64 experiment, read
for facts only; no capture of a kiosk exists. The port answers as a
controller with the station in its Pak slot. A read from `0x8000` returns
32 bytes of `0x85`, the identifier the game checks at power-on after it
writes `0xfe` and `0x85` blocks there. The write-up's log shows zeros read
after the `0xfe` write; answering `0x85` always follows the Project64
station and is a model choice. Only the last byte of a write to
`0xc000` counts: it sets the station's step. The game writes `0xcc` before
its save and `0x33` after it, `0x5a` when the kiosk may reset the console,
and `0x01`, then `0x02` for each photo, then `0x04` around the print
display. A read from `0xc000` returns 31 zeros and then the step, so the
game sees its own step echoed. For half a second of guest time after a
`0x02` the last byte is `0x08` instead, so the game holds each photo on
screen; after `0x5a` it stays `0x08` until the console resets. Other blocks
read zeros. The echo, the hold length and the busy byte are model choices
that agree with the reported game replies. The station is part of the
snapshot and the cartridge fingerprint (`JSNP`), and a restore needs a
station in the same port. The station asks for a reset rather than doing
it; the host chooses how. The headless kiosk cold boots before the next
request, after the request's results are sampled, and keeps the station's
step and photo count and the cartridge save. Movies and
traces do not record it yet. The kiosk board, cartridge selector, printer
and print format are unmodeled.

### Cartridge audio DMA

Uncached AI words use the `0x04500000–0x045fffff` register region with
32-byte mirrors. AI uses bits 17:3 of the length write and bits 23:3 of
the DRAM address. A second length
write queues the programmed address and length. While full, writes to
the address and length registers are ignored. AI_STATUS reports FULL
in bits 31 and 0, BUSY in bit 30, and DMA enable in bit 25. The
cartridge register always reads one at bits 24 and 20. Reading AI_LEN and its covered mirrors reports the active remaining bytes rounded
up to eight, consistent with the nominal 64-bit transfer view. A length write
to an empty queue and promotion of a queued buffer assert the MI AI source
in bit 2, as in the pinned ares comparator. A nonempty buffer submitted
while DMA is gated waits for AI_CONTROL to enable memory reads. If the
head has yet to acquire a phase, AI_DACRATE can set the rate for both
queued buffers. The next enable establishes the phase at that rate. A
buffer promoted from a scheduled zero-length predecessor already has a
phase, even before the first enable. An enable write during playback
preserves phase. This permits libdragon's length-before-control submission. Disabling DMA during an active cartridge transfer keeps the
address, remaining data and queued buffer. The DAC phase continues on the
nominal clock. Re-enabling DMA resumes at the next sample deadline on
that phase without consuming RAM during the pause. A write to AI_STATUS
acknowledges the interrupt. A zero-length entry retires at the next
nominal sample deadline even with DMA gated. It occupies a FIFO slot
without reading RDRAM, emitting PCM or consuming an address carry.
An empty queue after completion raises no new IRQ.

AI samples physical RDRAM at the modeled frame boundary and presents signed
big-endian 16-bit stereo PCM through the existing capture API, one batch per
contiguous rate. The field clock
is 48,681,818 Hz for direct test programs and authenticated NTSC entry,
49,656,530 Hz for PAL and 48,628,316 Hz for PAL-M. Each stereo frame uses
`AI_DACRATE + 1` video clocks. The ceiling conversion to nominal CPU ticks
uses the cumulative frame count across contiguous buffers. The nominal
retirement order reads AI samples after SI and before PI completion on a
shared tick. The cartridge AI guest test compares publication on the
sampling tick with publication one retirement earlier, including replay
while both transfers are pending. A shared-buffer guest test also has AI
sample before the PI and SP writes, then checks that the SP beat publishes
last. The control advances the SP beat by one retirement. Real RCP
arbitration and DAC clock pins remain outside the model.

The production IPL3 audio fixture moves a sampled Joybus controller reply
from SI through SP DMA into DMEM. The guest RSP writes the four wire bytes
as one stereo frame and appends a known second frame. Fresh restores cover
the pending SI read, a running RSP and a queued AI transfer. Controls
changed after the read is issued leave the sampled frame intact.

If a DMA ends at an 8 KiB boundary, the delayed carry adds 8 KiB to the
next physical buffer address. Nonempty transfers must fit installed RDRAM
after the carry. The profile covers transfers with stable configuration and
the 16-bit PCM path. Rewriting the same 14-bit `AI_DACRATE` while the
cartridge DMA is queued or running preserves sample phase. Cartridge
`AI_BITRATE` writes ignore bits above the four-bit field. The existing
setting 15 remains accepted independently of programming order. Settings
1–14 are covered when the sample period fits at least 66
[half-bit periods](https://n64brew.dev/wiki/Audio_Interface?oldid=5924#0x0450_0014_-_AI_BITRATE)
of `AI_BITRATE + 1` video clocks each. For example,
[libdragon at 48 kHz](https://github.com/DragonMinded/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/src/audio.c#L206-L223)
uses 1,014 clocks per NTSC sample and 15 per half bit. The serial clock
shifts the same two 16-bit words. As in the
[ares sample path](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/ai/ai.cpp#L35-L48),
it changes neither the captured PCM nor the DMA schedule. The cartridge
AI keeps the last accepted setting and checks the fit whenever a buffer is
queued or playing, including a paused, gated or zero-length one: at an
`AI_BITRATE` or `AI_DACRATE` write, and at the `AI_LEN` that submits a
buffer to an empty FIFO, gated or not. The guest may write either register first. For example, the
[public-domain PeterLemon PCM examples](https://github.com/PeterLemon/N64/blob/7085543e4a19d8c539fc9e0a4d2869e788b4ed4b/Sound/PCM/SingleShot/MONO/8BIT/SingleShotMONO8BIT.asm#L22-L26)
write `AI_BITRATE` = 7 before `AI_DACRATE`. A write that would leave a
queued or playing buffer underclocked stops precisely. Before the first
`AI_BITRATE` write, the reset setting is unknown and not checked. Zero stops
the bit clock. It is accepted with no buffer queued or playing, and no buffer
fits it.

A new `AI_DACRATE` while DMA runs keeps the sample deadline in progress where the
old rate put it, and the new period applies from that deadline on, as with
the pinned ares comparator's already scheduled event (#377). The sample at
the kept deadline is captured at the new rate. A hardware reload or rescale
on the write would place that one sample differently, by less than one old
period (about 31,500 CPU ticks for DACRATE 16383), and keep the new period
after it. Mupen64Plus-style models that precompute one deadline per buffer
instead play the rest of the current buffer at the old rate. A pause after the change resumes on the same phase.
Rate changes while paused or on a zero-length entry and physical bit-clock
behavior remain uncovered. Underclocked serial output stops as described
above.

The in-memory cartridge snapshot retains active and queued DMA state, the
clock phase, delayed carry, serial setting, IRQ and any undrained capture. The fingerprint
appends an AI presence byte after SI. When present it appends the M1 AI
register and active transfer fields, video clock (BE u32), and frame count
from prior buffers and skipped DAC deadlines (BE u64). It then appends an
interrupt byte, a byte with delayed-carry in bit 0, paused in bit 1 and a
kept rate-change deadline in bit 2, a queued flag byte, and the last
accepted serial half period (`AI_BITRATE + 1`), or zero before any
`AI_BITRATE` write. A queued
transfer appends start and exclusive end physical addresses (BE u32 each).
A kept deadline then appends its frame number in the active chain and its
offset from the chain's start tick, which promoted buffers inherit (BE u64
each). The undrained capture is excluded from
the fingerprint, as in M1. See
[N64brew Audio Interface rev. 5924](https://n64brew.dev/wiki/Audio_Interface?oldid=5924),
[pinned ares AI](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/ai/ai.cpp),
and [pinned libdragon audio](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/audio.c).

### Cartridge video interface

Uncached VI words use the `0x04400000–0x044fffff` region with 64-byte
mirrors. Offsets `0x00`–`0x34` are VI_CTRL through VI_Y_SCALE. Offsets
`0x38` and `0x3c` and non-word accesses remain explicit unsupported exits.
Each register keeps the field widths of the pinned ares comparator: CTRL
bits 15:0, ORIGIN 23:0, WIDTH 11:0, V_INTR and V_SYNC 9:0, BURST 29:0,
H_SYNC 11:0 and 20:16, H_SYNC_LEAP, X_SCALE and Y_SCALE 11:0 and 27:16,
and H_VIDEO, V_VIDEO and V_BURST 9:0 and 25:16. CTRL also keeps bit 16,
libdragon's documented dedither enable, which ares drops. That readback is
unqualified. A VI_V_CURRENT store only acknowledges the interrupt.
VI_V_CURRENT reads the current line in bits 9:1 and the field in bit 0.
Direct cartridge tests start with zeroes except V_INTR, which is 0x100 as
in the comparator. At the [cold IPL3 handoff](#cartridge-ipl3-handoff),
V_INTR is 0x3ff, H_VIDEO is zero and no VI interrupt is pending, following
[IPL1](https://github.com/decompals/N64-IPL/blob/928f59089c18a95cbffa59938a18fa6032c5d78c/src/pifrom.s#L86-L90).
H_SYNC starts at 0x7ff and BURST at 1. Two direct SummerCart64 boots and a
bootloader control on an NTSC console read those values before libdragon
Stage 1 and again at ELF entry with output disabled
([Accu64 startup captures](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/boot.md#L556-L584)).
The earliest sample follows the development trampoline. Carrying those
values back to IPL3 entry and across regions and CIC families is an
inference. Raw power-on state and warm resets remain unqualified.

The line counter follows the comparator's whole-line model in video clocks,
48,681,818 Hz for direct tests and authenticated NTSC entry, 49,656,530 Hz
for PAL and 48,628,316 Hz for PAL-M. Ceiling conversion of the cumulative clock count
to nominal CPU ticks places each line start. A line starts after the
instruction at that tick, so a read on that tick still sees the previous
line. Guest time zero is the clock origin. The initial interval is 0x800
clocks. A blank VI (CTRL type 0) holds the vertical counter at zero but
continues horizontal timing at H_SYNC + 1 for RI refresh. With a zero
horizontal total while blank, retain the comparator's 0x800-clock check
as a fallback for unprogrammed timing; it applies only while blank. A CTRL
store that turns a blank VI on starts a field at the store: line zero
begins there and lasts H_SYNC + 1, keeping the field parity and leap
counter.
[Accu64 #1233](https://github.com/rcombs/Accu64/blob/165a09e81f4a26b0ef8cfff1f70ca0d927dbdf70/docs/qualification/timing-state.md#vi-short-restart)
stopped an NTSC raster at CURRENT 128 (line 64) for 0 to 4,096 Count.
After every hold, CURRENT next read 2 one programmed line after the
enable, and the field wrapped 783,485–783,632 Count after it. Longer holds,
including a VI that stayed off since reset, are inferred to match the
4,096-Count arm. Not modeled: after short holds CURRENT keeps its stopped
value until that edge, and holds of 256–2,752 Count add an edge to zero
within 108 Count of the enable. With a zero H_SYNC, the enable moves the
next line start earlier than the blank fallback had scheduled; a
cartridge field request that already chose its stop then ends at the
later tick, which affects host pacing only. An
active line start increments the 9-bit line. When the half-line (line × 2 +
field) exceeds V_SYNC, the line wraps to zero, the field toggles when V_SYNC is
even, and the five-step leap counter advances. The line at half the V_VIDEO
start is the field start. V_INTR raises the MI VI source (bit 3) on the line
the comparator selects: half of V_INTR when V_SYNC or V_INTR is odd, otherwise
by half-line and field. Line 1 lasts the H_SYNC_LEAP half chosen by the H_SYNC
leap pattern bit for the current leap step. Other lines last H_SYNC + 1
clocks. A duration is fixed when its line starts, so timing writes take effect
on the next line. If cold guest code enables CTRL before setting V_SYNC,
each line wraps to zero. The inherited H_SYNC gives 2048 clocks per line
until changed. Writing zero explicitly still selects one clock with active
output. Actual pixel fetches and analog timing remain outside the model.

`Machine::run_to_field` stops with `EventDue` just after the tick of a field
start. RDRAM and `Machine::video_registers` then hold what a field-start
scanout reads. It reaches the boundary by running to each scheduled line start
with ordinary run requests, so stopping there does not change guest behavior.
A blank VI, or one whose V_VIDEO start lies past the field's last line, never
reaches a field start, so the budget then ends the call. The
host renderer owns scanout, filtering and presentation.

`Machine::cartridge_field_rate` reports the ratio of fields to seconds
implied by steady VI programming. Ten fields span five pairs of V_SYNC + 1
lines each and two full leap patterns. The estimate excludes blank modes,
modes that cannot reach the active start on both parities, and counters
without a regular leap line or wrap. It has no effect on guest scheduling.

**VI requests and RDRAM timing.** On the timed cartridge path latch
RGBA16 source geometry at each line start inside V_VIDEO with nonzero
duration, WIDTH and horizontal step. A zero-length leap advances refresh
but has no read interval. Only the following line can request a page
on that tick. Treat the first group as due on the line edge,
even with H_VIDEO closed. The [vertical-window contrast](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1085-L1110)
persists with no horizontal aperture. Place the first source pixel at
ORIGIN plus twice the pixel offset. Use the integer part of the X offset
and the whole source row times WIDTH. Derive that row from the Y offset
plus the number of whole lines since V_VIDEO start times the Y step,
in 2.10 fixed point.

For each subsequent group of 16 source pixels, round its starting dot
up from the left edge using the X step. There are four VI clocks per
dot. Stop at the right edge or the next line, whichever comes first.
At X_SCALE 0x200 this gives 128 video clocks, about 123 NTSC Count,
close to the [124 Count cadence](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1304-L1331).
Each request records only the starting address in stable identity-mapped
RAM. CPU effects precede service on that tick. Other DMA on the same tick
leaves history unknown. No memory bytes, renderer work, line events,
interrupts or refresh advances arise from an in-line request.

Cached idle and resident loops may consume several requests
together at the end of a committed interval with no competing RDRAM
transfer. Preserve every row update through that tick. Stop before the
next line, DMA or timer and respect all observation boundaries.

The grouping, exact phase, effects of register writes within a line
and extension beyond the measured NTSC layouts are estimates. No row
traffic is inferred for 32-bit output. The separate picture-line term
for clean loads remains. This does not model bus occupancy, filter taps
or arbitration. The [visible ring](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L872-L903)
shows much larger delays than page displacement alone explains.

The in-memory snapshot copies the VI. The fingerprint appends a VI presence
byte after the AI fields. When present it appends CTRL, ORIGIN, WIDTH, V_INTR,
BURST, V_SYNC, H_SYNC, H_SYNC_LEAP, H_VIDEO, V_VIDEO, V_BURST, X_SCALE and
Y_SCALE, then the video clock (BE u32 each). The line (BE u16), field, leap
step and interrupt (one byte each) follow, then the video clock count at the
next line start (BE u64). If another read remains on this line, append
`VIRD`, a zero, the left edge in VI clocks (BE u64), the source byte
address for group zero (BE u32), horizontal step, width in dots and next
group index (BE u16 each). Validate its derived deadline on byte restore.
The latest field-start tick is host pacing state and
is excluded. See
[pinned ares VI](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/vi/vi.cpp)
and [pinned libdragon VI presets](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/src/vi.h).
`cargo test --locked -p pinch64-core --test rcp cartridge_vi::` runs the directed
cases, and `production_ipl3_guest_video_fields_follow_the_destination_clock`
in `cartridge_ipl3` covers both region clocks after a normal IPL3 boot.

### Cartridge host session

`pinch64_host::CartridgeSession` is the adapters' shared entry to normal
cartridge play. `boot` authenticates the image and starts the guest's own IPL3
through `Machine::start_shared_cartridge_ipl3`. This accepts optional committed
save bytes and a port 1 accessory. The session reports image and boot errors,
including a save whose size differs from the declared board. The machine owns
the normalized image. The session takes its identity from the mounted image's
SHA-256, so byte-swapped dumps match, and reuses the mounted image on a cold
reset. `run_field` holds one controller state on port 1 and leaves
ports 2–4 empty. [`Machine::run_to_field`](../crates/pinch64-core/src/m1.rs)
runs to the next field start with a `CARTRIDGE_FIELD_BUDGET` of
2,000,000 retirements. The exact engine respects that ceiling. The
[fast engine](#fast-engine) can finish one delay slot beyond it.
The budget exceeds a standard field, so a blank VI can end the request
with `NoField`. `run_field_with_controllers` also holds an optional controller state
on each of ports 2–4. `run_field_with_ports` accepts explicit occupancy for
all four ports. `set_extra_accessory` sets the slots for ports 2–4 between
requests, and a reset keeps every port's accessory, a Rumble Pak's motor
stopped. Exceptions the guest's own handlers take (interrupts, TLB, address,
software and coprocessor exceptions) continue inside the request. The
timed exceptions described above delay handler issue.
A delivery with no retirement
since request start or the previous delivery spends one budget slot, so
exception-only execution can exhaust the request. Renderer publications
spend no guest budget. Consecutive deliveries that retire nothing,
advance no guest time and leave the full state digest unchanged halt
with `Halt::Stalled` instead of looping. Any other stop halts the session with the machine's exit
until reset or restore. `take_audio` drains guest PCM, and `save` exposes the
committed EEPROM, SRAM or FlashRAM bytes for the adapter's single persistence
owner, and `controller_pak` the committed Pak contents. `reset` cold-boots the
same image with the committed save and inserted Paks. `reset_with_save`
replaces the cartridge save bytes and keeps the accessories. `reset_with_accessory`
changes the accessory on port 1 and keeps the save. `reset_with_media` accepts
both the port 1 accessory and an optional replacement save in one cold boot.
A refused save leaves the session unchanged. `attach_sd_card` attaches one
SummerCart64 board, with an SD card image or an empty slot, before the first
field. Every reset carries it as a power cycle would: a fresh, locked board
whose card keeps the sectors the guest wrote. Libretro adopts frontend storage
before the first field, applying any first-reset accessory choices in the
same boot. Ports 2–4 can be populated before the first guest tick.
For a rendered session the old Vulkan instance is destroyed
before creating the fresh RDP state. The new boot starts without a frame.
If renderer creation fails, the guest stays halted with its committed media
until a subsequent reset can create the renderer.
`snapshot` returns a `CartridgeSnapshot` of the machine tagged with the
cartridge identity, launch hardware and renderer choice, except while an RDP
submission awaits the renderer; `restore` refuses another cartridge's
snapshot, other launch hardware (including a different SummerCart64 board
or SD card image) or renderer choice, a different Pak type
on any port, or a different inserted Game Boy ROM (including empty versus
populated Transfer Paks). This check uses the full Game Boy ROM SHA-256 and
includes slots on disconnected controllers. Refusal leaves the session and
renderer unchanged. Mutable RAM, motor and protocol state can rewind with
the same hardware. Adapters remain responsible for checking durable card
and save bindings. A compatible restore clears any halt and rebuilds an
attached renderer (below).

`apply_cheats` applies a parsed `pinch64_host::cheats` file through those
host accesses at the boundary between requests, after the request has
published any deferred RDP output. It applies nothing to a halted session
or while `VI_CTRL` selects no pixel type, as during boot, so the start
depends on guest state alone and restored snapshots agree. The headless
runner and the libretro core's `retro_cheat_set` entries use it.

The machine stores RDRAM in guest byte order. paraLLEl-RDP addresses it as
little-endian 32-bit words, with guest byte `a` at host byte `a ^ 3`; the
crate builds only for little-endian hosts. The crate exposes guest byte order
and keeps the upstream layout private. Zero-copy import across this boundary
would need a canonical word layout or an explicit copy at synchronization
points.

With the `rdp` feature an attached `Renderer` selects `RdpOutput::Host` before
the guest first uses the RDP. At each `RdpOutputPending` it brings
paraLLEl-RDP's RDRAM up to date with the submitting store's memory version.
It draws the captured commands and publishes every changed byte before an
operation can observe the output. An incomplete capture or renderer error
halts. At each field start
it brings RDRAM up to date again, sets the 14 VI registers and keeps
paraLLEl-RDP's scanout as the session frame. The renderer holds all of RDRAM
(4 MiB, or 8 MiB with the Expansion Pak, whose renderer must be created with
that size) but does not receive all of it each time (#428). It keeps a mirror
of its own RDRAM and hidden RDRAM. To update the renderer before drawing,
it compares only the pages the machine reports as written since
the previous update (`Machine::take_rdram_writes_for_rdp`, described with
hidden RDRAM above), so comparing costs about as much as the pages the guest
wrote. Within each such 4 KiB page, the host uploads ordinary RDRAM from
the first through the last difference. The page has already been read in
full for this submission, so copying unchanged bytes between differences
preserves the input. An unchanged page needs no data upload. Hidden values
are compared and uploaded separately. A new or invalidated mirror still
needs a full upload.

On synchronous readback the host can repeat the preceding progressive
scanout. It compares all VI registers except the aligned framebuffer
origin. Before overwriting the old mirror it compares the exact bytes at
the two origins, including interpolation neighbors, against the new mirror.
The [source bound](../crates/pinch64-host/src/render/readback.rs) limits
the comparison to 1 MiB. It excludes wrapping or clipped starts, coverage
AA, divot, dither filtering, serration and frame-dependent gamma noise.
An RDP submission, blank, failed scanout or renderer rebuild breaks the
chain. Each repeat still prepares the frame, records any requested dump
and waits for a mirror upload to finish before its staging pages can be
overwritten. It advances the VI counter, rotates the native frame context
and returns a new owned copy of the pixels in the synchronous staging buffer.
Frontend Vulkan images always use ordinary scanout. No reuse state enters
the session snapshot.

In play, alone or in a room, the session worker submits the scanout and
leaves the wait and copy to one [picture reader](../crates/pinch64-player/src/player/readback.rs)
(`CartridgeSession::set_pending_pictures`). The session frame then stays empty
and `take_pending_frame` hands the picture over. The reader waits outside the
observation lock. It can wake the UI even after play pauses. A field known to
be dark, a rewind to an earlier point, timeline change or session end
invalidates unfinished delivery. The renderer's thread (below) can also find
a field dark: it then finishes as an empty picture, which clears the screen
in its turn. The UI takes only completed pixels.

Such a session also doesn't wait for the field's last drawing. At the field
start it copies the pages that the machine reports as written, takes the output
that the machine still defers (`Machine::send_rdp_output`) and gives both, with
the VI registers, to [a thread of the renderer](../crates/pinch64-rdp/src/field.rs).
That thread compares the pages and uploads what changed, prepares and submits
the commands and scans out. paraLLEl-RDP returns from a scanout only after its
command thread has prepared all earlier drawing. The thread then waits for the
GPU, reads back what the commands can have written and finds what changed.
Until the publication it alone has the host's copies of RDRAM and hidden RDRAM.
Only the copy at the field start and the publication itself need the machine,
so the guest runs on. The commands have read their
textures from the renderer's own RDRAM, which guest writes reach only at the
next upload, so the machine now guards only the pages and ranges that they
write. The host publishes them before any other use of the renderer: at the
first conflicting guest access, before output that the machine deferred after
them, or at the next field start. An access that conflicts only with the sent
commands leaves the later output deferred. The guest and every picture are
the same as when the field start waits, and drawing reaches the GPU at the
same points of the guest's run. Because a request can return with drawing
still in progress, a snapshot, a restore and cheats first wait for it, and
another host access to RDRAM needs `CartridgeSession::finish_drawing`. An
error on the renderer's thread halts the session at the publication.

Between field starts, a guest about to change what deferred commands load
needs only that they were taken with the memory as it is. Such a session then
gives them to the same thread without a scanout, and the access goes on. Games
that rewrite a texture for every picture would otherwise wait there for the
drawing. A frontend's device still waits.

On a frontend's device the session does the same for every field with a
picture. Only the thread that runs requests may use the frontend's queue, so
it does the thread's work itself: all but the wait for the GPU and the readback
at the field start, and those at the publication. Without imported RDRAM, the renderer's mirror is
read back after each submission, so there the field start still waits.
Skipped pictures publish at the field start, and on a private device so do
sessions without a picture reader.

The scanout still reads the renderer's RDRAM after the call returns,
so the next host access, rotation or scanout waits for its fence first. That
wait also reports a lost device and halts the session. Image scanouts for a
frontend and skipped ones are fenced the same way. A renderer reads back
every picture still in use before it is rebuilt or destroyed.

After drawing, the host reads potentially written spans of the bound color and
depth images, including the corresponding hidden RDRAM. Rectangle readback
includes both edge rows after clipping to the scissor, including the lower
row that COPY and FILL can reach. Inverted row ranges retain the full
scissor bound from row zero, as do rectangle pass overlap checks because
tile initialization can read beyond the written rows. Triangle spans use
the first and last rows intersecting the signed primitive bounds clipped to
the scissor. Addresses wrap at the active RDRAM size. The
[write tracker](../crates/pinch64-host/src/render.rs) owns the exact bounds;
debug builds compare whole RDRAM and hidden RDRAM to detect escaped writes.

To publish data, the host can send the first through last changed byte
of each target together when unfiltered input still matches raw storage
throughout that span. This preserves every unchanged gap. The machine
copies the data without deriving hidden bits or recording another upload.
If storage may differ, return separate runs of changed bytes so a newer
write in a gap survives. Hidden values have their own changed runs.

Low chip current can make an RDRAM read differ from the stored byte.
If such a byte lies inside a possible write span and readback equals the
filtered input, the host cannot tell whether the renderer skipped the byte
or wrote that same value. Publishing the whole span could overwrite untouched
neighbors. Skipping the byte could lose a store. The session halts with
`AmbiguousRdramWrite` before applying any part of that completion.

The session loads hidden RDRAM alongside RDRAM through `Rdp::set_hidden_rdram`
or `Rdp::write_hidden_rdram`. It returns only each value's two ninth bits to
the machine. Upstream's I4 color store writes back the alpha it loaded from
hidden RDRAM, or zero in COPY mode, so a renderer initialized from the
machine's values holds no wider values; the session still resends any it
finds. At the diagnostic 2× scale, upstream refreshes its scaled copy only where a
color or depth word changed. After each host write to hidden RDRAM, the shim
therefore also copies the written values into every scaled sample, the same
values upstream's refresh would copy.

A rendered session can snapshot once it has published RDP output and
captured continuation from a healthy renderer. Restore requires the same
renderer choice (`RestoreError::OtherRenderer`). The in-memory session
snapshot carries the RDP primitive index and VI frame index
that seed the pinned renderer's noise shaders, plus the VI previous blank flag.
Restore rebuilds the renderer and applies these scalars after replaying TMEM
and registers. The fresh renderer displays its next frame at the next field.
The current scanout options need no previous Vulkan image for continuation.
A fresh renderer holds zero TMEM. Other TMEM is
written into the renderer's own RDRAM and loaded with one 16-bit Load Block
of 2048 texels and `dxt` 0 into tile 0, which copies RDRAM to TMEM
unchanged. Then the recorded state commands replay in order and overwrite
every register the upload set. TMEM can only be nonzero after a Set Texture
Image, so the record holds the texture image. The upload sends no Set Tile
for tile 0: the fresh renderer's power-on tile settings (RGBA 16-bit at TMEM
0, no clamp flags), which no Set Tile can produce, already suit the load.
Zero TMEM is not uploaded, so the 4-bit power-on texture image stays too.
Tile 0's size returns to the record's, or to the power-on zeros through a
Set Tile Size. Texture loads update their tile bounds in the canonical record
and the renderer, including empty transfers that retain the existing TMEM.
The next submission or field then sends all
of RDRAM and hidden RDRAM. Debug builds compare the rebuilt TMEM with the
record. The session retires the old Vulkan renderer before creating its
replacement and applies the machine snapshot after the replacement succeeds.
If the rebuild fails, the session reports it and rebuilds the previous renderer
from the live machine. If both rebuilds fail, the session halts with the live
machine, its media views and its latest available CPU frame. An explicit retry
can rebuild that renderer without changing the guest timeline.
Each restore creates a fresh paraLLEl-RDP command processor. A healthy
renderer keeps its Vulkan device, and so its compiled pipelines, after
draining all work, destroying the processor and clearing its RDRAM
allocation. On a frontend's device the images the frontend may still draw
stay alive through the replacement, and the drain holds the frontend's queue
lock; an undelivered scanout is discarded, and the next field start makes a
new one. The existing image and queue lifetime rules otherwise apply. Pending
output or a renderer halt excludes reuse. A failed rebuild destroys the old
renderer, so on a frontend's device only images the adapter retained stay
valid; recovery builds from scratch.
Without a renderer, a guest
submission that reaches RDRAM halts with the core's unsupported-access exit.
`cargo test -p pinch64-host
--test cartridge`, plus `--features rdp` on a Vulkan device, runs authored
guests booted through libdragon's compatibility IPL3.

### M1 direct-load diagnostic

The M1 loader enables the base 4 MiB RDRAM window at physical address zero.
It shares the KSEG1 reference path and retains the M0 loader and state identity.
Aligned halfword access uses big-endian bytes. A misaligned load or store exits
before the faulting instruction changes state. `JR` transfers after its delay
slot, with misaligned-target failure occurring on the subsequent fetch.

The portable profile uses one retired instruction per nominal 93,750,000 Hz CPU
clock and an NTSC video clock of 48,681,818 Hz as documented by libdragon.
Retirement remains deterministic across hosts. This timing covers the diagnostic
boundary and DMA ordering, with CPU pipeline and detailed bus contention outside
its scope. KSEG1 word accesses reach the modeled SI, AI and VI registers. Other
addresses, access widths and modes retain explicit unsupported or address-error
outcomes.

- SI accepts a 64-byte port-1 Joybus read request (`01 04 01`, four bytes of
  response space, `fe`, and control byte 1). A guest write DMA prepares PIF RAM.
  A guest read DMA samples input at the issuing instruction's pre-retirement
  time and transfers its result to RDRAM after one intervening retirement.
  The modeled SI busy and completion bits follow that order, and the DRAM
  address reads back as the last written word after the read DMA. Direct PIF RAM
  access, other channels and commands, serial waveform timing and CPU interrupt
  delivery remain outside this profile.
- VI uses a fixed NTSC field of 263 lines with 3094 video clocks per line. The
  progressive line register is readable while enabled. At each field boundary
  the core latches the configured RDRAM image for 16-bit replicate mode with
  unity scales and an aligned origin. Scanout uses the programmed active
  aperture and row stride. Its output is packed big-endian RGBA5551. Filtering,
  analog output and non-profile timings remain outside this scope.
- AI reads one enabled, eight-byte-aligned PCM DMA at a time. It produces
  big-endian signed stereo samples in address order with `DACRATE + 1` video
  clocks per pair. The diagnostic output holds up to one maximum-length DMA
  worth of unconsumed PCM at one rate. A missed drain or rate change marks the
  capture incomplete if samples are lost. It has no effect on DMA or on guest
  register writes. The host owns resampling, buffering and presentation.

The M1 snapshot and digest use the `pinch64/m1-state/v2` tag and the CPU field
encoding used by M0, followed by 4 MiB of RDRAM and the modeled VI, SI and AI
state. This includes the last scanout, held controller and last sample time,
PIF RAM and pending SI/AI DMA. The snapshot appends the unconsumed PCM and
its capture status for replay. Draining the capture has no effect on the
digest. Scalar fields are big-endian, with explicit tags for optional values.
Restore validates before replacing
live state. The exposed capacity is an upper bound for this profile and format:
base RDRAM, maximum described VI aperture, AI transfer length and fixed metadata.
Host padding and content identity checks belong to the adapter. Snapshots from
other profiles or encodings are rejected. The unchanged M0 digest still uses
its 16 KiB RAM window and M0 tag.


## Memory, code and execution

Distinguish virtual/physical addresses, register accesses and host pointers. Specify what cached/uncached CPU access, instruction fetch, DMA, RSP and graphics each observe. Guest cache state and instruction visibility are separate from host code caches. A physical RAM write is not a universal guest instruction-cache invalidation rule.

Reference execution, executable IR, demand JIT and any future cached/precompiled execution share this contract. Every permitted exit reconstructs the state needed by events, exceptions,
snapshots, and another backend. Preserve ordered device accesses and precise
exceptions. Bound native execution by the next required observation or event.
The [code lifetime contract](#shared-compiler-and-code-lifetime) governs entry
guards, publication, and fallback to ordinary execution.

Values may remain in host registers between justified boundaries. Safe batching
must still cover memory observers, faults, debug stops and declared instruction
budgets as well as interrupts. A next-event deadline is valid only for the devices
and conditions it covers. Active DMA and CPU-clocked RSP work can observe or change
memory while CPU interrupts are disabled. For example, two uncached reads can see
different values when SP DMA advances during the first read's modeled stall.
Computing both reads before advancing that work changes the second observation.
Use smaller exits or qualified helpers where a larger region cannot preserve it.

Reference execution can retire a cached kernel
`beq $zero, $zero, .` with a `nop` delay slot from the current instruction
cache. A [cached flag wait](../crates/pinch64-core/src/reference/idle.rs)
can also retire a taken branch and the unchanged load in its slot.
During active RSP execution or SP DMA, both preserve the branch, delay slot
and any load interlock. Before the next timer, device or request boundary,
a running RSP with no SP DMA, single-step or owed tick can advance local
instructions on each due 2:3 clock. The CPU commits Count, Random, time and branch
phase together. The same local SP register moves can run here. Other COP0
moves and BREAK use the ordinary tick path with the real SP and DPC
interfaces. An unsupported local word publishes the completed CPU
prefix and leaves the RSP tick owed for ordinary retry. The run loop handles
request stops, deliverable interrupts and RDP publication.

During an SP transfer the same [per-tick DMA service](../crates/pinch64-core/src/reference.rs)
used for CPU stalls can run inside this idle window. A transfer can
overwrite the backing memory of the loop or flag without changing the
resident cache lines. Before handling an external RSP effect or reporting
a fault, commit the elapsed CPU phase and advance Random once per
retirement. Recheck interrupts and deadlines after ordinary RSP issue.

### Implemented CPU IR

The executable CPU IR lowers LUI, logical operations and signed and unsigned
less-than comparisons. The latter two groups use full-width operands. On
COP0-enabled profiles it also lowers checked ADDI, ADD and SUB, wrapping
ADDIU, ADDU and SUBU, their doubleword forms, and word and doubleword shifts.
Checked results go through the common precise overflow path. Doubleword
shifts use the low six bits of a register count or the immediate count with
the high bit selected by the extended encoding. Restricted doubleword
shifts take the reference exception path. Conditional traps use the same
signed or unsigned comparisons and precise Cause.Tr entry as reference.
The IR folds constant operands
and simplifies logical identities and repeated inputs.

Equality and signed-zero branches, including their covered likely and link
forms, use the common branch path for targets, delay slots, annulment, and
the supported and unsupported nested cases. The path resolves a valid branch before writing
a link. J, JAL, JR and JALR use the same jump target, delay-slot and link
rules as the reference. Aligned byte, halfword, word and doubleword loads
and stores use the common width-specific translated bus. Reads still reach
the bus when their destination is zero. Restricted LWU, LD and SD take the
existing reference exception path before the access. Partial-word and partial-doubleword
loads and stores use the same translated RAM merge and cache visibility
rules as the reference path.

CPU IR COP1 transfers share the canonical FPR and FCR accesses and their
effective width and usability checks. An accepted CTC1 write commits
FCSR before any resulting floating-point exception.
COP1 memory transfers use the same raw register views, translated bus
and cache rules in both paths. CU1 is checked before address checks.

Integer IR uses the live COP0 usability check for CFC0, CTC0, BC0 and
the accepted unallocated CO functions. These instructions retire
sequentially and preserve register, latch and branch state.

COP0 moves through MFC0, DMFC0, MTC0 and DMTC0 use the current register
state and guest clock before retirement. Cause reads include live interrupt
inputs. Accepted writes capture the full GPR source in the transfer latch.
Both execution paths use the same width, privilege and register rules.
ERET uses the same exception-return effect in both paths, including
ErrorEPC precedence, live privilege and LLBit clearing.
TLBR, TLBWI, TLBWR and TLBP use the same live COP0 staging registers,
current Random index and entry validation in both paths.

COP1 ADD, SUB, MUL and DIV at both precisions use the same arithmetic,
register views, rounding, FCSR effects and precise floating-point exception
delivery as reference execution. The live CU1 and FR settings govern each use.
COP1 comparisons update FCSR through the existing predicate path. BC1 reads
the condition bit at execution and uses the common branch and slot rules.
COP1 moves, sign operations, square roots and conversions share their
existing raw register, rounding and floating-point exception effects.

Each lowered instruction uses the common fetch, retirement and event
boundaries. The reference decoder runs uncovered words through the same
machine. A caller can switch engines at a stop or after restoring a snapshot.

### Shared compiler and code lifetime

Within the ordinary machine contract, demand compilation, preparation from
observed code, and broader static discovery differ in how they find and prioritize
work. They consume the same qualified N64
semantics, lowering, publication, dispatch and exit mechanisms. Source recovery or
a complete function map is unnecessary for partial useful compilation. Broader
regions must retain valid alternate exits and unknown indirect destinations.

Unknown targets, absent artifacts, unsupported operations, and failed guards
fall back at a valid guest boundary before an invalid effect occurs. Continue
through ordinary execution in the running session. Fallback cannot repair an
already incorrect effect. Compatible snapshots must remain usable through the
ordinary path when compiled artifacts are absent or rejected. Compilation
workers consume immutable inputs and revalidate before publication. Code remains
alive while executable references exist.

| Identity | Distinction needed by the consumer |
| --- | --- |
| Content | Original normalized image, effective patched image and applicable provenance |
| Executable object | Section/overlay, transformed or decompressed bytes, and relevant relocations |
| Loaded instance | Active mapping/address space, load lifetime and visible instruction generation |
| Compiled artifact | Applicable guest view and assumptions, compiler/lowering and execution-contract versions, host ABI and features |

A virtual address alone cannot identify code. Overlays can reuse it, and RAM can
differ from the guest instruction-cache view. Use the existing identity and loaded
state owners; introduce extra identifiers only where these distinctions matter.
CPU/DMA writes, aliases, cache operations and mapping changes follow modeled fetch
visibility. The execution owner controls publication, active references, direct
links and retirement. Invalidation must prevent entry through stale links, and
restore must retire or reject obsolete work before it can affect restored state.
Timing-contract changes can invalidate generated code even when its bytes match.

D21 stages qualified demand compilation and safe lifetime first. The optional
persistent-cache and known-code preparation experiments consume their relevant
identity, publication and continuation contracts. In-memory preparation does not
depend on adopting or deciding persistence; use adopted reuse in comparisons
when available. M6-01
owns broader discovery; useful diagnostic analysis can begin earlier. D30's bounded
native experiments consume their relevant contracts without waiting for all M3,
M5, cache adoption or beta delivery. M3-08/#6 and M3-09/#7 retain this same-machine
scope. Preparation and artifact lifetime for a separate runtime initially belong
to M6-01/#3 and M6-02/#4, with reuse of common facilities where their actual
consumers justify it. Their product qualification remains separate.

### Execution strategy selection

D29's [whole-game objective](EXECUTION_STRATEGY.md) permits interpretation,
cached/IR execution, demand compilation and prepared or optimized regions to
cooperate within this same machine contract. The execution owner selects only
qualified implementations using current code/context, host capability, diagnostic
requirements and measured costs. Compilation scheduling and program knowledge
remain outside canonical guest state; their availability cannot redefine guest
effects or timing. CPU and RSP have separate qualification and coverage.

Unknown targets and incomplete function or overlay knowledge retain ordinary
dispatch. Guest call/return structure need not match a host stack; every exposed
boundary must have a valid guest continuation. Hot profiles can prioritize or
guard an optimization but cannot establish closed control flow or authorize a
service replacement. Bound optional workers and reject stale results before
publication. Safe preparation does not require persistent storage.

Selection among equivalent implementations is distinct from switching into a
runtime that cannot reconstruct ordinary guest continuation. D22 cannot select
that runtime under performance pressure. Native services still obey D30, and
persisted snapshots retain D31's current compatibility boundary.

### Fast engine

`Machine::set_engine` lets a host run the same guest on the
[fast engine](../crates/pinch64-core/src/reference/fast.rs). It is off unless
a host asks for it. The [player](../crates/pinch64-player/README.md) does on
x86-64, in rooms too, unless a developer forces either engine, the headless
tool with `--fast`, the
[libretro core](../crates/pinch64-libretro/README.md#engine) on x86-64 unless
its option says otherwise, and the
[Android game activity](../android/README.md#android-evidence-and-limits)
([D34](DECISIONS.md#d34-delivery-boundaries), [#2304](https://github.com/boburning/pinch64/issues/2304)).
It is not an equivalent implementation: its timing is coarser, so the guest
reaches other states than on the exact engine. The module documentation states
the whole timing. In short, memory is coherent apart from SP DMA, which reads
what the data cache would not have written back yet, or what the CPU changed
since the time that the RSP has reached, an instruction and a line fill have
fixed costs, and the RSP and the devices catch up with the CPU at the end of
slices of up to 3,072 ticks, or before any instruction that they could
notice. While neither the RSP nor the RDP has work, a slice can take 24,576
ticks and pass most video lines. An instruction that could start such work
ends it. Sound samples due in it are read from RDRAM when it ends, so they can
show what the CPU or a transfer wrote up to 262 microseconds after them.

Instruction results are the exact ones, apart from the FPU Inexact flag: an
instruction that the fast engine does not run takes the exact engine's own
step. The RSP shares the exact engine's block compiler, whose blocks the fast
engine builds without a pipeline. Its timing is as deterministic as the exact
one. How much the host asks for at once, when it draws and where it takes a
snapshot change nothing.

One known limit: the RSP's interrupt can reach a CPU that runs ordinary code
one slice late, 33 microseconds. A program that stops the RDP or RSP without
waiting for it can then find it still at work.

What the engine adds to guest state is there exactly while it runs the guest,
in snapshots and digests too. It names its timing by a profile number. A
snapshot of an earlier profile goes on under the current one, and counts as
that from then on, if what it stores still means the same (`CONTINUES` in
`fast.rs`). Any other profile is refused. Only a load that accepts another
build can meet one. `Machine::restore` brings the engine of
the snapshot. If the host chose the other one, that one takes over between two
later instructions, at a place where nothing is unfinished. Going to the fast
engine writes back and drops the guest caches and completes SP DMA. Going back
starts with empty caches. A code record or replay describes the exact engine
and keeps the guest there.

`Engine::timing_profile` names the rules and their fixed costs.
`Machine::engine` reports the active engine. `Machine::engine_since`
dates its last handover in guest ticks, starting over at boot or restore.
This observation belongs to the [run report](TESTING.md#guest-timing)
and stays out of guest state, snapshots and digests. An exact step inside
a fast slice continues under the same profile.

#### Compiled CPU functions

The fast engine compiles busy CPU functions while the guest runs, on its own
and without per-game input
([#2584](https://github.com/boburning/pinch64/issues/2584)). The owner
[switched it on](DECISIONS.md#december-31-automatic-compilation-is-the-current-main-route)
for players on Windows and Linux on January 1, 2027. The player and the
libretro core enable the Cargo feature `compiled-cpu` on those systems with an
x86-64 processor, without a setting. Other targets interpret the CPU. The
headless tool does too, unless a build with the feature gets `--compile-cpu`.

The guest does the same with or without it, and however late a function is
ready. Compiled code works on the interpreter's own registers and memory. It
calls the interpreter's CACHE operations, floating point and divisions, and its
loads and stores where the table below does not cover them. It takes a block's
time before the block runs, and leaves any word that needs more to the
interpreter before that word has an effect.

- [Choosing](../crates/pinch64-core/src/reference/fast/compiled.rs): transfers
  to an address without compiled code count there. A busy address asks for the
  function around it, and another thread compiles it from a copy of its words.
- Validity: a function runs only while RDRAM holds the words it was made from.
  They are compared again after anything else wrote to one of their pages.
  Compiled stores never write to a line of code in use.
- [Loads and stores](../crates/pinch64-native/src/cpu/access.rs): one shared
  routine for each opcode completes an access itself if its line is in a small
  table, and calls the host's function otherwise. The host lists a cached line
  of RDRAM after such a call, when the next access would only move the data. It
  takes the line out when its cache record changes. It empties the table when a
  mapping or the cacheability of KSEG0 changes, or when anything but a burst
  changed a record. New code in use ends all direct stores until the host
  allows them again. While the RSP runs, a store outside cached KSEG0 is direct
  only in the line that was posted last, since any other has to be posted.
  Debug builds check the whole table before compiled code runs.
- Lifetime: the functions belong to one `Machine` and are host state, outside
  snapshots and digests. They survive a handover between the engines and a
  restore to the same RDRAM size. A session that asks for the exact engine has
  none. All are freed when there is too much machine code.
- [Boundary](../crates/pinch64-native/src/cpu.rs): `pinch64-native` owns the
  machine code and all unsafe steps. The core lends it registers through a
  safe trait, whose layout is checked.

### Research inputs and prepared code

Per-machine records stay outside guest state. [Code recording](TESTING.md#code-recording)
observes distinct instruction-cache fills and cartridge DMA requests.
[Store attribution](../crates/pinch64-core/src/code_record.rs) also
tracks CPU stores and reads of cartridge bytes in RDRAM on the stepped
path. [Replay](../crates/pinch64-core/src/code_replay.rs) uses a separate
diagnostic machine and never feeds guest state. [Retirement records](TESTING.md#retirement-records)
count PC/word pairs and call targets. The [observer](../crates/pinch64-core/src/retire_record.rs)
counts skipped idle work separately. Recording retirements keeps execution
stepped without extending draw windows.

Use the existing loader for normalized cartridge identity, developer tooling for
trace annotations and the execution owner for candidate preparation. For ordinary
machine execution, keep external data optional and outside the guest machine,
boot requirements and serialized state. Header fields and revision catalogs can
locate records. Exact normalized
identity scopes their use. Only the actual instruction view and runtime mapping
can establish the scanned words for a translation, particularly after relocation,
decompression, DMA, cache operations or an overlay replacement.

| Information | Authority |
| --- | --- |
| Symbol or inferred function | Scoped diagnostic annotation with provenance |
| Observed branch or load | Evidence for that run; candidate discovery and preparation priority |
| Validated code/mapping candidate | Ordinary translation under the existing guards and lifetime rules |
| Independently qualified native equivalent | Behavioral substitution only within its declared conditions |
| Enhancement or patch | Explicitly selected behavior under its own applicability and feature contract |

Start with a useful exact-revision ELF symbol/section source or the demonstrated
subset of another reviewed format. Project build systems and arbitrary importer
scripts stay outside ordinary play. A small internal projection can carry sections,
loaded mappings, observed entries, candidate ranges and needed relocations. Add
types or engine relationships only for an actual consumer. Bound observations;
detailed traces and expensive inference remain explicit development work.

Names and observed edges cannot suppress unseen destinations or authorize an
unqualified replacement. Validate candidate bytes/mappings and revalidate under
the same publication, execution and retirement rules as demand compilation.
Persistent native artifacts come from this installation's trusted compilation
path and remain replaceable. A matching digest of untrusted native code cannot
establish safety. Missing, stale or rejected optional information leaves the
supported ordinary path available. See [ecosystem findings and experiments](ECOSYSTEM.md#where-research-enters-the-machine).

A prepared-runtime integration may begin with validated exact-revision facts
before demonstrating automatic discovery. Players must not need to supply source,
symbols or manual annotations. Distinguish inferred and execution-learned facts,
imported or shipped facts, manual descriptions and behavioral patches; record
their provenance, applicability, acquisition effort and maintenance separately.
Imported knowledge can establish a useful integration control without proving
automatic preparation. Ordinary supported ROM launch remains independently
available when optional knowledge is absent or rejected.

### Native specialization and services

D30 retains the E17/E18 experiments under M6-02. The [prepared runtime](#prepared-native-runtime)
has a separate contract. E17 qualifies a bounded native
routine against its best ordinary compiled form. Begin with a diagnostic capability
and qualify the declared scope before production activation. Define code identity,
calling convention, memory/aliasing requirements, faults and flags, guest-time effects,
observation boundaries and refusal conditions. Prefer refusal before effects or
a justified interval in which the operation can finish. Once effects commit,
fallback must resume their corresponding partial guest state without repeating
them. Recognition alone does not establish behavioral equivalence.

E18's early service experiment uses an authored guest baseline with a timer,
message queue, yield/resume and a real callback into translated guest code.
Include a supported dynamic-code or indirect-call boundary and independently
specified blocking, wake and callback order. It can start once those consumed
contracts exist; whole-game support is unnecessary. Use Pinch64-owned explicit
service state and the shared scheduler where compatible. Reuse the same service
implementation in a second independently built fixture before extending it.

Shared-machine classification requires enough ordinary guest state to resume
reference/IR execution at **every exposed stop, yield, event and restore boundary**,
including pending effects. An explicit Rust continuation alone cannot establish
this property. Qualify a claimed compatible checkpoint by restoring and continuing
with native substitutions and artifacts disabled. If indispensable service state
or behavior cannot materialize as ordinary guest continuation, the experiment
has a separate runtime contract, even without host threads or native stacks.

A separate native session can still share the compiler, program information,
qualified service code and application services. It must qualify its own output,
lifecycle, progress and host features. Ordinary-save exchange and checkpoint
compatibility are different claims; mid-game transfer, replay, rewind, netplay,
achievements and libretro support do not follow automatically. D22 never selects
or switches execution runtimes to meet a quality target. No public plugin ABI or
process framework is needed before a real consumer requires one. See the
[execution qualification cases](TESTING.md#shared-execution-and-native-qualification).

### Prepared native runtime

The [December 23 execution architecture direction](audits/2026-12-23-execution-architecture.md),
recorded at the owner's request, consolidates this section with
[ownership](#ownership), [memory, code and execution](#memory-code-and-execution),
[code lifetime](#shared-compiler-and-code-lifetime), [strategy selection](#execution-strategy-selection),
[research inputs](#research-inputs-and-prepared-code) and [graphics and restore](#graphics-restore-and-persistence)
for work under [D33](DECISIONS.md#d33-delivery-boundaries). It names the
execution contract apart from the technique that runs it, and it authorizes no
work. The contracts in this guide still apply where the two differ.

For [E21](IMPLEMENTATION_PLAN.md#december-23-status), M6-01/#3 owns the code map
and preparation. M6-02/#4 owns the native build, runtime and parallel base runtime
gate. E20's delivery checkpoints closed as superseded. Select established components by measured fit,
provenance and maintenance cost. A research use of another translator does not
approve a permanent additional compiler or a complete external runtime stack.
The existing E17/E18 findings and authored receive-window evidence are inputs;
completing or repeating those experiments is not a prerequisite for this distinct
contract. Add only the missing semantic and ownership checks the candidate needs.

The candidate that [passed its own declared transfer
test](EXECUTION_STRATEGY.md#hybrid-with-the-games-own-kernel) answers most of
the ownership questions below by not replacing services. On its research branch
`Machine` stays the only owner of memory, devices, RSP and snapshots, and the
guest kernel stays the scheduler. A candidate that replaces services must still
answer each of them.

Before implementation, identify the owners of authoritative execution data,
memory, scheduling, service state, callbacks, pending work and external effects.
The current [player's `Active` state](../crates/pinch64-player/src/player.rs)
owns a concrete [CartridgeSession](../crates/pinch64-host/src/cartridge.rs),
progress, snapshot, pacer and mixer. `CartridgeSession` owns `Machine` and its
renderer. Prototype a coarse candidate session adapter headlessly,
then extract the product interfaces actually consumed by the gameplay proof.
Do not make the first experiment depend on a general backend framework.

| Boundary | Existing implementation and candidate responsibility |
| --- | --- |
| Memory and live state | `Machine` owns ordinary memory, CPU and device state. The candidate declares authoritative memory, code visibility and live-state owners, including the state its interpreted fallback consumes. Sharing content identity does not require the same live layout or two mirrored authorities. |
| Scheduling, services and fallback | The [reference engine](../crates/pinch64-core/src/reference.rs) advances machine time and unfinished operations. The candidate owns its clock, scheduling, service state, callbacks and pending effects, and the rules for entering and leaving unprepared code. |
| RSP | The [RSP implementation](../crates/pinch64-core/src/rsp.rs) and DMA/clock integration are machine-bound. The public [run_rsp](../crates/pinch64-core/src/diagnostic.rs) is a diagnostic entry, not a general task adapter. Identify the candidate's execution, memory, DMA and completion route for the required microcode; reuse must qualify that bridge. |
| Rendering | The low-level [Rdp wrapper](../crates/pinch64-rdp/src/lib.rs) exposes commands, controlled RDRAM access and VI/scanout independently of `Machine`. The host [Renderer](../crates/pinch64-host/src/render.rs) synchronizes memory and publishes effects through `Machine`. A candidate bridge owns input versions, completion, memory visibility and resource generations before reusing this renderer stack. |
| Audio and input/output | The current player drains session audio and images, samples input and paces from machine ticks. The candidate supplies its declared input boundaries, clock and output batches; shared presenters, mixer and pacing policy require the corresponding timing, cancellation and lifecycle evidence. |
| Progress | [Progress](../crates/pinch64-player/src/progress.rs) reads saves, clocks and Paks through `CartridgeSession`. Adapt the consumed progress interface after proof, retaining exactly one persistence owner and qualified ordinary-save interchange. An imported runtime must not start a competing save writer. |

Share content identity, validated knowledge, ordinary saves, input/output services
and evidence through qualified interfaces. Keep knowledge and provenance distinct
from a guest program representation consumed by translation, and from disposable
host artifacts. Add representation detail for an actual consumer rather than
requiring one universal IR. Persistence is an independent option. Preparation may
run before play, with bounded resources, visible progress, cancellation and
validated publication; a failed or cancelled attempt must preserve usable
content, saves and prior prepared data. Players need no installed compiler or
separate per-game project. Do not hold active progress ownership unnecessarily
while preparing code.

Describe pause, stop, reset, failure and resume, including state in host stacks
or threads. D31's current machine snapshot format does not prescribe the candidate
live layout. Native calls, reconstructible continuations or a hybrid may be
appropriate; neither native stacks nor explicit continuations alone decide
restorability. Before substantial production commitment, demonstrate the
[bounded continuation contract](TESTING.md#native-continuation-before-adoption).
Runtime-specific, same-build checkpoints are sufficient for this evidence; they
need their own identity and qualification before being offered as a feature.

Compiled functions and interpreted fallback may cooperate inside the runtime's
declared memory and scheduling contract. Exercise a transition through unprepared
code and back with the route's relevant service/device effects and callbacks,
without lost or duplicated effects. An interpreter supplies CPU execution, not
missing service semantics. A mid-session handoff to the ordinary machine requires
separately proven state conversion; ordinary launch availability does not provide
that conversion. Retain distinct CPU/RSP semantics and qualify the actual
graphics/audio handoff. This experiment does not authorize broad service or task
substitutions in the default machine.

Use a bounded real-game route, then freeze the shared runtime, translator
modifications, integration bridge, generic recognizers, preparation and reusable
continuation machinery before a different engine or service-pattern workload.
Qualify runtime reuse and automatic preparation separately. The historical
[delivery checkpoints](IMPLEMENTATION_PLAN.md#prepared-native-gameplay-and-transfer)
document the original [gameplay and transfer evidence](TESTING.md#prepared-native-gameplay-and-transfer).
Longer preparation can earn adoption through measured benefit; persistence is
independent. A successful demonstration ends in an adopt, adapt, narrow or reject
decision before product integration, accounting for maintained runtime/compiler
paths, upstream changes and whether those paths coexist, converge or retire.

An adopted path uses existing Slint and Rust session services where qualified,
initially with explicit launch-time selection for supported content. Identify the
runtime and its contract version separately from the existing native/reference
CPU mode, and expose only qualified capabilities to launch, progress, reports and
controls. Future automatic launch selection needs its own product decision;
D22 quality control cannot choose or switch runtimes. Ordinary-save compatibility,
checkpoints, replay, rewind, netplay, achievements, Android and libretro each need
their own evidence. Design state ownership early; these complete feature
implementations are not gates for the first gameplay proof or the ordinary
Windows/Linux beta.

#### Keep a port-like profile possible

A port-like profile would add replaced library services, a display-list
renderer, game patches and looser timing to a native build, one game at a time.
None of it is built or authorized, apart from the one
[December 29 experiment](DECISIONS.md#december-29-one-replaced-service-experiment), and
exploration and landing under [D35](DECISIONS.md#d35-delivery-boundaries). The
owner agreed on December 28, 2026 to keep the way open ([#2338](https://github.com/boburning/pinch64/issues/2338)), so work
on native builds follows these rules:

1. Generated code keeps time accounting, cache-line records and stale-code checks
   behind one helper interface, so that a profile can leave them out.
2. Every build, save state and route result names its timing profile
   ([#2230](https://github.com/boburning/pinch64/issues/2230)).
3. The engines share one source of instruction behavior, or the same
   [instruction cases](../tools/bench/README.md#compare-cpu-instructions-across-engines)
   check each of them against the exact machine
   ([#2231](https://github.com/boburning/pinch64/issues/2231)).
4. A code map may name library routines, each name marked observed, inferred or
   validated. A native build needs none of them. A name found by comparing bytes
   is inferred.
5. Keep one clean boundary where graphics tasks leave the CPU side. Add no coupling
   across it.
6. A game's kit records the identity of its graphics microcode.
7. The generator and its helpers take on no new x86-only assumptions. Compile
   their output for ARM64 when they change.
8. The exact machine and the interpreter stay, as reference and fallback.

A library name does not permit a replacement. In the
[first measurement](https://github.com/boburning/pinch64/issues/2338#issuecomment-8176726035),
names found by comparing bytes and carried between the two games with named
answer keys were right for 79 of 82 and 64 of 64 scored labels. Over all functions
of the first game's key, not only the mapped ones, that falls to about 91%. About
half of the library routines in those maps got no name, and a third game got almost
none. Some contradictions were only naming differences. Those that matter, over all
the forms tried, were a routine taken for its twin, which differs only in an address
that the comparison ignores, a game's own changed version of a library routine, and
an unchanged wrapper around that version. From this, marking a name *validated*
takes at least comparing the ignored addresses and checking the routines it calls in
the same way. A replacement must still meet the
[native specialization contract](#native-specialization-and-services).

## Graphics, restore and persistence

Reuse [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) and its existing shaders initially. Qualify memory visibility, completion, auxiliary state, VI, resource ownership and snapshots as integration work. Its existence alone does not prove those Pinch64 contracts.

Queued GPU work must consume the source contents valid at its modeled access time. Preserve the required version or enforce the dependency when CPU/DMA activity overwrites memory. Dirty flags alone do not preserve historical inputs. Host GPU completion
cannot make a future guest write visible early or schedule a guest interrupt.
Wait in host time when a result is needed to preserve the guest order.

Restore and resource recreation establish a new resource generation. Stop new submissions and quiesce or safely detach previous work so old writes cannot reach restored memory. Reject obsolete callbacks too; generation checks on callbacks alone cannot stop already submitted GPU writes. Materialize state required at the chosen guest boundary without completing future guest operations merely to simplify saving.

Keep cartridge saves distinct from versioned snapshots. Each adapter has exactly one persistence owner for cartridge and Controller Pak data. Standalone adapters provide safe writes and interruption recovery; libretro follows frontend conventions without a competing standalone save writer. Its cartridge save memory uses the [Mupen64Plus-Next combined layout](../crates/pinch64-libretro/README.md#save-file-layout) with separately scoped larger board extensions. Qualify interchange against the chosen frontend and receiving core. Rebuild disposable host resources on restore and report incompatible snapshot schemas or behavioral assumptions clearly.

The graphics substitution boundary is guest command delivery, input versions,
publication of native effects and VI requests. Keep queue, import and layout
details in the renderer integration and surface/image handoff in presenters.
See the [graphics strategy](GRAPHICS_STRATEGY.md#architecture-and-safeguards).

### Recorded graphics tasks

Groundwork for pictures between those of the game
([#420](https://github.com/boburning/pinch64/issues/420)). The core's Cargo
feature `graphics-tasks` is off, and no player or other crate enables it.

With it, [`Machine::record_graphics_tasks`](../crates/pinch64-core/src/graphics_tasks.rs)
hands the host each graphics task as the guest starts it: the RSP, RDRAM and
the RDP's register state at that moment. RDRAM is copied by the pages written
since an earlier copy. When the task ends, the host learns which loaded data
and textures were not in RDRAM at its start, because some games go on writing
a list while the RSP reads it. Recording is host observation. Guest state,
time and digests don't change, and a restore abandons the task in progress.

`GraphicsTaskRunner` runs such a task again on a second RSP with memory of its
own, on any thread, and returns its RDP commands. An observer sees each
transfer into DMEM and may change it. What a matrix or a vertex is depends on
the microcode, so the core leaves that to the observer.

## Player workflows and host boundaries

An attempted restore, reset or resource replacement publishes a new session
view only when its required state and resources are usable. During a recoverable
attempt, preserve the previous machine and output view. Where native resource
ownership requires a contained halt, surface failure, retire unusable output,
and preserve or recover the pre-attempt session and its confirmed progress,
including accepted media changes that have yet to reach durable storage.
Hold save, accessory and other irreversible effects from rejected or
speculative timelines. Check
freshness at the affected owner before accepting delayed work or committing
output. Use the existing session and adapter ownership boundaries.

Give each host enough session information to explain whether content is ready,
which accessories and input ports are active, what progress is committed,
and whether recovery is possible. Keep detailed execution reasons available for
diagnostics. The adapter translates them into a player-facing explanation and
an applicable recovery action. Use existing result and capability boundaries
first. Add fields when a workflow needs them. Keep presentation text, host
paths and settings out of canonical state and prevent diagnostics from
introducing guest reads with side effects.

The host owns physical device discovery and assignment. The machine observes
N64 controller/accessory state and explicit changes at defined guest boundaries.
Keep the input sequence independent of host timing and controller identity so
covered replay can reproduce it. Restore/replay comparisons identify the first
divergent boundary. Keep host output timing and live device identifiers outside
the guest comparison. M4 local multiplayer needs distinct ports and reliable
assignment. Future rollback also needs cross-host/version agreement, cheap
restore and controlled side effects, which are separately qualified.

Keep user-data paths independent of package versions and development data
isolated from ordinary player saves. For durable progress, qualify when each
owner reports a commit or failure. Preserve recoverable originals through
failed import or migration. Validate snapshot identity and content before
replacing the live session, and keep
snapshot restoration distinct from external persistence. The user-facing
workflow identifies the effect of restoring an older state on later in-game
saves or Pak commits. See [beta acceptance](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria)
and the [measurement protocol](TESTING.md#player-experience-measurement-and-release-budgets).

### Local cartridge content preparation

M4-01 prepares a standalone cartridge image in shared Rust host code. A raw
dump and a chosen archive member follow the same cartridge layout and byte-order
rules. Only canonical effective bytes reach the session, hardware resolver and
save ownership. Archive names, paths, compression, and library metadata are
locators or display data. They have no authority over progress, compatibility,
patch applicability, snapshot identity or compatible compiled code.

M4-09 presents choices and cancellation while preparing content on the session
worker. Selection uses archive order and an open, read-only source. Duplicate
labels remain distinct choices. Selected bytes are revalidated before launch.
Ordinary Open is a Home action. The player completes its existing End session
and progress workflow before mounting another game. Preparation creates no
extracted files, does not start a guest and has no authority over writable profile
paths. Failure and cancellation before publication leave existing progress intact.

Android M4-05 retains platform document URIs and grants. Qualify a bounded
seekable input or temporary private staging under that owner before offering the
same archive UX. The libretro frontend retains delivery and archive selection
under M4-06, using the core's existing raw cartridge contract. The optional
M6-19 library may discover members and cache metadata with the usual source and
identity validation on launch. [Qualification](TESTING.md#compressed-cartridge-qualification)

### Automatic hardware configuration

M4-01 owns one deterministic Rust resolver at the shared host/session launch
boundary. Headless, standalone desktop, Android and libretro supply normalized
inputs and use the same policy. Use `CartridgeImage`'s whole normalized-image
SHA-256 for cartridge identity. Media such as DD disks and Game Boy cartridges
use the applicable validated media identity in their own format domain. Resolve
the hardware before opening a writable save destination or starting the machine.
Adapters discover host capabilities, translate explicit user/frontend selections,
validate media access and own presentation. The core validates and applies the
resolved machine configuration and implements device behavior. Keep file I/O,
host discovery, renderer selection, backend selection and D22 quality decisions
outside resolution.

Inputs distinguish revision-scoped hardware claims, chosen mode, user defaults
and overrides, validated media and existing assignments, the build's qualified
device paths and negotiated host capabilities. Outputs distinguish the effective
boot hardware, four independent device/slot assignments, media bindings, and
reasons or conflicts. Distinguish verified required, verified optional, observed
incompatible, and unknown claims for each relevant revision, mode and port. A
qualified protocol implementation, an available host route and a verified game
claim are separate facts. Keep hardware facts, host capability decisions,
verified equivalent optimizations, compatibility exceptions, and optional
enhancements distinct. A temporary compatibility exception records exact
applicability, provenance, reason, evidence, affected mode and build, a focused
regression, and a removal condition. Record whether the exception changes guest
observations and when to reconsider it. Prefer a shared fix. An exception that changes guest
behavior requires explicit scope and consent in the effective configuration and
replay or session agreement.

**Launch policy.** Auto is the default for each hardware choice. The adapter
supplies the values and their origins within its authority. For standalone,
resolve a session choice first, then the saved choice for the exact content in
the current profile, then the profile default. Apply this per port to devices
and slots. An explicit Auto at any layer invokes the resolver for that choice.
An absent override inherits the next layer. For example, if a profile has
Rumble Pak and a title's port 2 is set to Empty, saving Auto for port 2 makes
it resolve automatically on relaunch. Clearing the title override instead
inherits the profile's Rumble Pak. The adapter persists preferences separately
from media and from a checkpoint's concrete topology. Libretro supplies choices
under the frontend's own option and device ownership. A feasible explicit
manual setting, including empty, wins over a recommendation. If it conflicts
with a known requirement, show the conflict and offer Auto, compatible choices
or a qualified alternate mode. Allow an intentional supported override with its
limitation. If a choice is impossible or unsafe (for example conflicting writers
or a different save board for existing progress), require an explicit safe path
before proceeding with the affected operation. Keep the requested value visible.
For each unresolved Auto choice, use this order within the feasible candidates.

1. Choose verified hardware needed to boot and run the selected mode. If a base
   requirement cannot be met, explain that before ordinary launch. If only an
   optional mode is affected, offer the supported base path and what the mode
   needs. Ask for a grant or a new media selection when an existing validated
   binding cannot satisfy it.
2. Favor the game's verified save path. Keep a previously assigned compatible
   card where applicable. Use a new virtual card only on the owning storage path
   and with an unambiguous new identity. Automatically initialize only a new
   card. When verified progress requires a Pak, provide it without a setup step
   where the adapter can safely do so. A requirement that shares a slot with a
   mounted save is a visible conflict. Retain the original assignment and durable data
   until a qualified, authorized transition can preserve them. Never select a
   card by guessing from arbitrary saves, a file size or a matching filename.
3. Honor other selected supported features, then choose verified optional
   enhancements for applicable ports when they leave the save path available.
   For example, use a verified optional Rumble Pak when no higher-priority
   choice occupies the slot. Host vibration is a separate output route. A pad
   without haptics can still drive the same emulated Rumble Pak and guest state.
4. Use a stable generic baseline for unknown, conflicting or missing evidence.
   Preserve safe, explicitly assigned media and controls. Default to the
   backward-compatible Expansion Pak machine, as the owner decided on
   December 13, 2026 (the base machine where software declares the Pak
   unused) and the ordinary controller. If the game has no save on a
   cartridge or disk, or is known not to keep its progress there, put its own
   Controller Pak in port 1, since a game that keeps progress then has nowhere
   else for it. Otherwise put a Rumble
   Pak there only if the header ID is on the list of games that use one, or
   its own Controller Pak if the ID is on the list of games that keep extras
   on one. Some others stop at a Pak they don't know, or no longer offer the
   progress on their cartridge. Leave the other unassigned slots
   empty where no verified need applies. Allow manual selection and documented software-declared
   homebrew configuration within its validated scope. Rejecting a malformed
   image or unsupported boot path remains a loader or machine decision.

One standard pad has one accessory slot. Consider valid cross-port placements
only for a verified game/mode/seat arrangement. A banked or combination device
enters as its own qualified protocol. A modern wheel, keyboard or touch control
can map to a standard pad. A differently reporting mouse, VRU, keyboard or
specialty controller instead needs its own guest device. Render a short,
actionable status only when helpful. Make per-port device, accessory, mode,
media, origin and reason inspectable. M4-09 exposes those details and reset to
Auto in settings and puts supported manual changes within reach of Pause.
Show whether a change applies to this session or is saved for the next launch.
Returning a choice to Auto reevaluates that choice at its supported boundary
without deleting saved data. A restored checkpoint uses its validated concrete
configuration and topology, independent of the saved preference.

**Evidence and data.** Maintain one source of launch hardware facts consumed
through M4-01, with M5-02 compatibility observations referencing the same
revision, mode and facts. Keep test outcomes by build/backend/host, external
identity aliases and optional performance hints out of the selection rules.
Resolve imported CRC, MD5, SHA-1, header and product-code candidates against
verified normalized local identity. Verify each revision before transcribing a
claim or explicitly establish equivalence for that claim. Filename, short title,
same serial, and upstream inheritance alone establish no equivalence. Keep
unsettled and missing fields unknown and record conflicts and qualified negative
observations separately. Never treat an upstream default or omitted flag as
positive or negative hardware evidence.

Keep field- or behavior-level source revision, locator, scope, evidence status,
rights and rationale alongside a record or shared source reference. Favor
existing typed Rust data/build tools for a small corpus. Evaluate a checked-in
declarative format with the workspace's supported tooling if growth warrants
one. At adoption require schema and semantic validation, unique keys, alias and
equivalence checks, deterministic ordering and reproducible output from pinned,
cleared inputs. Bundle a versioned offline release; no network, service, AI or
filename inference is required for play. Distribute only cleared data. Review
community corrections as ordinary source changes with a scoped evidence record
and regression, without requiring a separate service. See the
[source audit](HARDWARE_RESEARCH.md#data-sources-and-adoption).

For the player and libretro, Auto uses 8 MiB unless the normalized `ED` header
declares the Pak unused. If memory use is unspecified, an exact match in
[Expansion Pak requirements](HARDWARE_RESEARCH.md#expansion-pak-requirements)
records a requirement. A manual 4 MiB selection still boots and reports a
conflict for a declared or recorded requirement. This
table supplies no cartridge board, port or save identity.

M2-02's existing ares-derived header board lookup and `ED` declaration are
separate evidence mechanisms inside the current boot path. Inventory their
covered cases and converge on one selection path before switching product
launch. An unresolved header board can be presented as a hint. Preserve
existing supported boot behavior and progress through explicit, tested
compatibility and recovery. Never use a legacy header-only match to silently
claim an exact revision or adopt existing writable progress for modified or
unknown bytes. M4-03 owns any durable identity/layout migration and its backup,
validation, refusal and rollback paths. Preserve installed old profiles, saves
and recoverable originals when a catalog correction changes a default.

**Moves, persistence and continuation.** Pin the effective startup hardware and
the data/policy versions used to choose it for the session. Record mutable
topology and accessory protocol/media state at each checkpoint, with changes
ordered as guest-visible events. Catalog versions and explanation text can
explain a choice. Continuation and peer agreement depend on the actual hardware,
media and behavior/schema contracts. An update cannot re-resolve an active
session, change its persistence ownership or invalidate compatible state solely
because the catalog version changed. At restore, validate the saved boot
configuration, actual devices, media identity, in-flight work and compatible
schemas before replacing a live session. If safe recovery requires an old
configuration or compatible media, offer an explicit recovery action. Preserve
the current session and durable bytes on refusal.

Use M4-02's per-port manual swap at a device-specific qualified guest boundary.
Validate both sides before a change. Preserve pending SI/device work, outgoing
media, last durable progress and ownership. Complete or defer pending work
according to the modeled protocol, check the outgoing commit or retain a
recoverable copy before releasing it, and publish the qualified removal and
insertion status/order. Refuse or defer on failure without silently switching
or losing bytes. Stop or reconcile host haptics at the committed boundary.
Memory, cartridge-board and other reset-only changes apply through an explicit
restart once ongoing progress is safe. Support change while running only for
qualified device/adapter operations. Guest probes or commands may support a
user-facing hint. They provide no consent or reliable intent to swap. Defer any
future automatic in-session switch until a repeatable revision/mode-specific
trigger, user-authorized intent, safe boundary and deterministic replay all
qualify. A host reconnect can rebind an input source without changing its guest
port or assigned card.

Keep one write owner per cartridge, virtual Pak, GB save or other writable
medium, with independent durable identity and validated format. A Transfer Pak
can be present with no GB cartridge. Limit selected compatibility to evidenced
pairings. Let users choose the ROM and separate save, or explicitly select a
read-only or isolated copy where meaningful. Two ports can mount separate
instances and media. Never share a writable destination between them. Persist
only confirmed writes and isolate speculative, replayed and verifier execution.
Raw I/O or other effects that cannot be replayed safely restrict the affected
features. Use the [multiplayer contract](MULTIPLAYER.md#deterministic-session-contract)
for peer agreement and event ordering.

Libretro supplies its device negotiation and explicit frontend options to the
resolver. It retains frontend-owned persistence, pacing and device authority.
Qualify the loaded-game serialization envelope before offering live topology
changes. Honor incompatible or refused routes with a clear limitation and a
qualified fallback if one exists. Android recovery uses the saved effective
configuration and binding identities, revalidates grants and capabilities,
and offers recovery if they changed. A changed input source or output route
alone cannot remount media or change guest hardware.

### Multiplayer boundaries

Each replica uses the same authoritative machine. Its input is the
guest-timed per-port timeline. Frontends bind physical devices to local
players and guest ports. Online session code handles peer and port ownership,
confirmation, prediction, pacing and recovery outside the machine.
Checkpoint consumers preserve all modeled state, pending operations and
guest-visible renderer effects. Keep normal persistence distinct from
speculative state and publish durable effects only from the eligible branch.
[D24](DECISIONS.md#d24-delivery-boundaries) and the
[multiplayer contract](MULTIPLAYER.md#deterministic-session-contract) define
the requirements and testable handoffs.

## Automatic quality outside the machine

D22 orders its objectives: preserve guest behavior, sustain intended speed and healthy audio with stable presentation/bounded latency, then maximize permitted quality. Full speed is a qualification target, not a promise on every device.

A small pure Rust host/session policy consumes explicit observations and capabilities. Keep guest speed, VI cadence, game-produced frames where observable, and host presentation rate separate. Identify waits and compilation; missing or stale metrics restrict decisions. The adapter validates and applies a requested change at a qualified boundary, then acknowledges its effective value and resource generation. Allow at most one trial in flight; cancel obsolete requests before application and ignore stale acknowledgements.

Use only supported, qualified optional controls. Live scale changes must preserve native/hidden/TMEM state, pending effects and visual history, with bounded transition and rollback cost. Otherwise select a qualified scale at launch. The policy must not alter guest clocks, cycle accounting, required synchronization/readbacks, accuracy, guest commands or execution runtime. Frontend-owned shaders and pacing remain frontend-owned. Audio callbacks never wait for a quality transition.

Use comparable observation windows, sustained pressure, hysteresis and slower recovery. Preserve manual bounds; keep disposable local startup hints separate from session adjustments and saved preferences. Reset trials on lifecycle/state changes and freeze unqualified speculative/replay adaptation. Explain an unmet target once no safe control can help. Operation and learning remain offline without automatic telemetry.

M0 defines the ownership seam only. M3 qualifies measurements and controls; the first beta renders at fixed native 1× by default under D32 and M6-27 supplies policy afterwards; M4-05/M4-06 integrate Android/libretro; M5-04 supplies sustained evidence. Optional caches/AOT and live internal-resolution changes do not become baseline prerequisites.

## Automatic player decisions

D27 makes evidence-based automation part of the normal launch. The player
can see applicable hardware, how the host will run and present the game,
which controls are assigned, whether progress is protected or recoverable,
and which optional capabilities are available. Select conservatively with
missing evidence and make manual choices accessible. Keep ordinary play
available offline. Use the existing machine, session and frontend boundaries.

### Authority and effective settings

Resolve by decision owner and setting type. A list of preference layers
cannot express guest requirements, host constraints or frontend authority.

| Authority | Resolution |
| --- | --- |
| Content and fidelity | M4-01 owns offline resolution of verified guest hardware through the [shared launch resolver](#automatic-hardware-configuration). A requirement supplies guest configuration, while recommendations remain advisory. When an explicit choice conflicts with a known requirement, explain the affected scope and use the resolver's supported override or refusal. Unknown content retains generic supported execution and explicit choices. |
| Capability and frontend contract | Identify actual backend/device support, permissions, eligible controls and negotiated frontend ownership. Constrain combinations and report unsupported ones. Libretro honors its frontend-owned input, audio, presentation, persistence and session contract. Standalone preferences have no authority over those controls. |
| Player intent for an owned control | Use the first present choice from the applicable session choice, exact-content override and global intent. Explicit Auto at any of those scopes requests automatic resolution for that choice. Session constraints such as admitted netplay configuration can reject a choice with a reason. A per-game reset inherits the global choice. A separate action selects Auto at the appropriate scope. Preserve unavailable choices as intent until the player changes them. |
| Automatic choice | For an inherited or explicit Auto, start from qualified built-in defaults for the capabilities in use. Apply scoped evidence and, for qualified host performance choices, current local hints within the user's bounds. A recommendation can be offered without changing execution. D22 owns performance learning and acknowledged session adjustments. |
| Effective value | Attribute the applied value to its owner, scope, reason and automatic or explicit origin. Show pending application and unavailable preferences separately, with the usable fallback or next action. Publish only the current resolution. Reject stale requests and callbacks after a user choice, content switch, restore or resource recreation. |

Keep durable intent separate from session choices, effective observations and
disposable hints. Key per-content preferences to exact effective identity where
they could affect behavior or ownership. A grouped library title supplies no
implicit choice of revision, save, patch or checkpoint. Automatic fallback
does not rewrite saved preferences. Native presentation is the baseline.
Automatically applying an optional guest-visible modification requires an
explicit opt-in covering that class and an exact validated recipe, current
integrity policy and compatible session agreement. First evaluate that opt-in
in M6 after explicit single-title launch and restore identity qualify.

### Recovery and optional resources

Treat a proposed content, media or configuration switch as a transaction at
the owning session boundary. Prepare and validate bounded inputs and preserve
the running session where supported, or retain a verified recovery route
before releasing it. If a supported path can recover only committed ordinary
progress, tell the player before replacing the live session and preserve that
progress. Commit the replacement only when the candidate is ready
for its claimed start path and the outgoing progress has a known durable
outcome. Failed or canceled preparation, initialization or restoration leaves
recoverable originals and valid prior recovery data. Delayed writes and
cleanup belong to the correct session and storage generation.

Protect ordinary committed game and accessory saves independently of
checkpoint support. The owning adapter retains the previous recoverable
version through replacement, reports write failure and lets the player retry
or export when possible. Protect the affected prior version before destructive
restore, overwrite, migration or upgrade. Treat free-space queries as hints
and check actual write/commit results. On storage conflict, preserve both
versions for explicit resolution. Reconcile interrupted commits during reopen.

For the declared standalone cartridge/Pak recovery scope, complete recovery
and storage-conflict decisions through application controls, including a
platform picker, without manual profile-file moves or renames. Identify the
game/card and distinguish confirmed live progress, stored contents and the
selected copy using known source or age information; timestamps and checksums
do not establish better game progress. The existing persistence owner revalidates
the selected media, required binding and expected destination generation at
commit. A changed destination invalidates the earlier choice; revalidate and
obtain a renewed explicit choice before replacement. An unavailable writer
requires refusal or retry, never bypassing its ownership. Apply the preservation
rules above. A safe export/end followed by normal recovery is valid; live media
replacement and a history browser are not required. Qualify the
[complete recovery journey](TESTING.md#ordinary-save-recovery-journey).

Periodic or background checkpoints require qualified snapshot continuation
and a supported lifecycle and storage route. Capture a coherent boundary;
perform compression, durable publication and bounded rotation off the
foreground path where possible. Schedule by useful progress and available
budget, coalesce pending work and retain the last validated checkpoint until
a newer one commits. Crash handlers have no role in guaranteeing recovery.
Keep user snapshots and their undo/history, automatic recovery, ordinary
saves, preferences and caches independently identifiable with retention
appropriate to their owner. Apply frontend-owned persistence rules.

Use existing owners for optional firmware, artwork, local speech models, texture
and shader resources, and generated renderer or execution caches. On acquisition
show the source, size and purpose and obtain the applicable permission or
consent. Validate identity, format, integrity and provenance before use, and
qualify license, distribution and update authority for that channel. Use
bounded, recoverable staging and scope removal to owned data. User-supplied
files stay recoverable. Generated caches are rebuildable, use versioned
input/implementation/capability identity where relevant and can be cleared
independently of saves, installed assets and settings. Offline play, ordinary
Open and local recovery do not depend on an optional feed or a download.

## Investigation and evidence

Inspection is side-effect-free: a diagnostic peek is not a guest bus read. Materialize relevant JIT/renderer-held state at a documented comparison boundary without advancing guest behavior. Compare observable effects and ordering as well as registers/memory; a partial struct hash is not complete machine equality.

Begin with bounded execution, redistributable cases, explicit result states and reproducible commands. Add richer traces, checkpoint comparisons and reducers when useful evidence exists. Keep expensive tracing off by default and record truncation. Shared semantics demonstrate backend agreement, not independent hardware truth.

Record the guest time, event kind, address or resource, and relevant payload
for selected observations. Use the [testing guide](TESTING.md#observe-the-real-contract)
for evidence and the [subsystem plan](IMPLEMENTATION_PLAN.md#6-subsystem-implementation-specifications)
for staged delivery.

## Content, progress and external consumers

Resolve a direct path, archive member or local patch recipe through the same
content-loading boundary as ordinary Open. Track location and optional catalog
metadata outside the guest. Identify the effective bytes via the existing
canonical normalization and whole-image digest. Resolve the corresponding
hardware configuration before selecting saves or starting execution. A
filename, metadata key or achievement-service hash helps discovery, while
effective content plus guest configuration governs checkpoint and session
agreement. Preserve base identity and patch provenance separately when needed.
Treat changes to guest execution, timing, memory/readbacks, or guest inputs as
part of the applicable deterministic configuration or input record.

A library can retain multiple locations for one image. A Controller Pak is an
independently managed card with an explicit port assignment. Keep its storage
identity independent of the current game or port. Ordinary cartridge media
has its own board/layout and progress identity. Use the existing persistence
owner for commits, imports, backups, exports and recovery. Extensions and
filename matches are candidates for explicit conversion. Keep imported originals
and existing destination progress recoverable, and qualify exact round trips
where promised. Concurrent or externally changed opaque saves require explicit
conflict handling that preserves versions. Local writer coordination and
generation checks have a filesystem-specific scope and do not establish
distributed locking. Disclose the scope on removable or synchronized roots.

Optional library artwork follows the [M6-19 production plan](ARTWORK.md).
Game/release groupings and provider mappings are host metadata linked to the
existing exact-content resolver. Keep display names and provider hash conventions
separate from normalized content identity. An artwork match, refresh or user
correction cannot select saves, alter compatibility/hardware decisions or gate
launch. Unknown content remains eligible for local artwork and ordinary Open.

Shared Rust application services own matching, background acquisition, cache
policy and durable overrides; the frontend receives local references and availability.
Preserve user selections across provider/catalog updates and keep local originals
and protected selections outside evictable caches. Downloads and data updates
use bounded, validated staging and retain usable permitted local results on
failure. Providers, credentials and art networking stay out of the guest machine
and ordinary launch prerequisites. Libretro retains frontend artwork ownership.

Separate durable saves, settings and optional user history from checkpoints and
rebuildable caches. A bundled/portable install or alternative data directory
uses the same ownership rules. Restoring a checkpoint changes session state.
Choose and disclose how its restored media can become a later durable commit.
Playback and verification of externally shared input recordings use isolated
media and effects by default. The shared [session contract](MULTIPLAYER.md#deterministic-session-contract)
owns guest boundary, ordering, checkpoints and effects for rollback and replay.
A user movie adds initial-condition, format, completion and divergence evidence
at that boundary. It does not define another machine timeline.

The standalone launcher contract is a host-facing invocation of the same
session and save owner. Keep it separate from developer CLI arguments and the
libretro ABI. Frontend-supplied paths are input references, while writable
destinations derive from the selected storage policy and explicit actions. Make
normal exit/commit, launch failure and recoverable host failure distinguishable.
Expose capabilities where a consumer needs them without leaking private
locations or freezing internal representation.

## Untrusted inputs and recoverable failures

Treat guest programs, archive members, patches, textures, saves, snapshots,
symbols, movies and network data as untrusted. Keep path authority and durable
mutations with the adapter. Bound input reads and expansion before allocation
or object creation. Scope limits by operation, including cumulative decoded
size, working memory and work queues when several entries or operations are
involved. Reject or cancel before publishing a result. Archive entry names,
guest strings and remote identifiers do not authorize host reads or writes.
Validate replacement data before touching live or durable state. Keep
temporary writes under the destination owner's control and qualify replacement,
reopen, disk exhaustion and interruption on the supported storage path.

Narrow [unsafe and FFI ownership](#ownership) applies to renderer, frontend,
JNI and any native execution boundary. Qualify native code publication,
retirement, executable permissions and teardown on the selected hosts. D21
permits installation-local disposable artifacts with qualified provenance and
invalidation. A checksum of externally supplied code is only an integrity
check. Refuse untrusted, mismatched or invalid compiled artifacts and use the
available valid path. Regenerate corrupt caches without changing manually set
preferences or durable progress. Optional networking follows its own reviewed
[session trust and persistence model](MULTIPLAYER.md).
Keep future debugger and scripting facilities explicit and bounded. Use local
endpoints or local observations for the first debugging scope and require a
separate decision for externally reachable or host-executing extensions.

Default diagnostic exports include the build, backend, capabilities, applicable
content and failure categories needed for the reported scenario. Preview what is
shared. Keep private paths, identifiers, session credentials, raw memory,
save bytes and proprietary assets out of default exports. Ordinary play remains
offline without telemetry or remote service authority. See [qualification](TESTING.md#product-boundary-qualification)
and [private vulnerability reporting](../SECURITY.md).
