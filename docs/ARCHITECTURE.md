# Architecture

This document summarizes the approved design in [Implementation Plan v1.4](IMPLEMENTATION_PLAN.md). It describes intended contracts, not implemented capabilities. The [decision register](DECISIONS.md) distinguishes approved choices from proposed tools and conditional experiments; [testing](TESTING.md) defines the evidence needed for a claim.

## Product and host boundary

Pinch64 runs ordinary supported N64 cartridge images through one instance-owned Rust machine. Native compilation accelerates that machine; normal play does not require a decompilation, a recovered function map, or a separately compiled game port. Arbitrary RSP microcode runs through the modeled processor and device interfaces.

Windows and Linux receive the first complete standalone workflows, alongside a first-class libretro core and headless tools. Actual ARM64 execution and Android integration begin early; complete Android product qualification follows desktop/libretro. Initial host scope is 64-bit. macOS, 64DD, netplay, additional systems, and broader enhancements remain expansion work.

## Ownership

These are ownership boundaries, not a mandate for one crate per row. Start with a small workspace and split crates when dependencies or deployment justify it.

| Component | Owns | Boundary |
| --- | --- | --- |
| Machine | Canonical state, guest time, bus/device coordination, cartridge state, execution orchestration | No windows, host sleeps, swapchains, or compiler objects |
| CPU execution | Decode, reference semantics, executable IR, selected native lowering | Uses the machine's memory and observation contract |
| RSP execution | Scalar/vector semantics, accumulators/flags, local memory, DMA/status and execution progress | Retains distinct semantics; no required per-game graphics/audio substitute |
| RDP/VI integration | paraLLEl-RDP integration, rendering/scanout state and required state materialization | Host GPU completion does not define guest time |
| Host runtime | Work queues, compilation jobs, resource lifetime, output delivery and adaptive-quality policy | No second guest scheduler or compatibility model |
| Desktop/Android adapters | Files/storage, input, audio devices, presentation, lifecycle and user settings | No fork of CPU/RSP or machine behavior |
| Libretro adapter | C ABI, callbacks, capability negotiation, frontend synchronization and serialization | Respects frontend pacing, graphics and save ownership |
| Developer tools | Diagnostics, observations, comparison, replay and measurements | Inspection does not alter guest behavior |

Keep reference CPU/RSP diagnostic builds independent of compiler, Vulkan and GUI dependencies. A full-machine case requiring RDP results still needs a valid renderer. Use concrete modules and narrow state access; add traits at actual substitution boundaries. Proposed interface names in the full plan are explanatory, not a stable public ABI.

## Canonical state and guest time

Canonical state contains everything modeled that can affect a later guest observation: CPU registers/control/translation/cache state; RSP registers, vectors, accumulators and flags; physical/local memory; device registers; interrupt and transfer progress; RDP/TMEM/auxiliary state; VI/AI progression; cartridge/accessory state; and serializable guest events.

State can be explicitly owned inside a reused foreign component; its meaning must still be captured completely. Host pointers, compiled addresses, compiler IR, Vulkan handles and native thread stacks are not authoritative serialized state. Early state tests qualify only the implemented subset.

Use exact integer/rational clock conversions and documented event ordering. Distinguish an operation's request, resource access, visible effects, emulated completion/interrupt, and host computation completion. Retain explicit progress for interruptible operations so continuation neither repeats nor loses effects. Add timing detail from N64 evidence; a universal cycle-by-cycle simulator is not required before the first diagnostic.

Host pacing may wait for results while guest order stays fixed. Host elapsed time, thermal pressure and GPU completion must not choose guest event order. VI fields and region behavior determine output progression; there is no universal fixed 60 Hz machine loop.

## Memory, code and execution

Distinguish virtual/physical addresses, register accesses and host pointers. Specify what cached/uncached CPU access, instruction fetch, DMA, RSP and graphics each observe. Guest cache state and instruction visibility are separate from host code caches. A physical RAM write is not a universal guest instruction-cache invalidation rule.

Reference execution, executable IR, demand JIT and any future cached/precompiled execution share this contract. Every permitted exit reconstructs the state needed by events, exceptions, snapshots and another backend. Preserve ordered device accesses and precise exceptions; native execution must stop at required observation/event boundaries rather than merely checking time after an arbitrarily long block.

Unknown targets, absent artifacts and rejected optimized assumptions fall back before an invalid effect occurs. Ordinary missing coverage continues within the running session through a correct available path. Fallback cannot repair an already incorrect effect. Compilation workers consume immutable inputs and revalidate before publication; code remains alive while executable references exist.

D21 stages qualified demand compilation and safe lifetime first, optional persistent reuse next, and optional preparation of known code after that. Broader discovery and native exports are M6 evaluations. A service-replacing runtime with guest execution represented by host threads or call stacks needs its own contract; it does not inherit portable snapshots or mid-game interchangeability.

## Graphics, restore and persistence

Reuse [paraLLEl-RDP](https://github.com/Themaister/parallel-rdp) and its existing shaders initially. Qualify memory visibility, completion, auxiliary state, VI, resource ownership and snapshots as integration work. Its existence alone does not prove those Pinch64 contracts.

Queued GPU work must consume the source contents valid at its modeled access time. Preserve the required version or enforce the dependency when CPU/DMA activity overwrites memory. Dirty flags alone do not preserve historical inputs.

Restore and resource recreation establish a new resource generation. Stop new submissions and quiesce or safely detach previous work so old writes cannot reach restored memory. Reject obsolete callbacks too; generation checks on callbacks alone cannot stop already submitted GPU writes. Materialize state required at the chosen guest boundary without completing future guest operations merely to simplify saving.

Keep cartridge saves distinct from versioned snapshots. Each adapter has exactly one persistence owner for cartridge and Controller Pak data. Standalone adapters provide safe writes and interruption recovery; libretro follows frontend conventions without a competing standalone save writer. Rebuild disposable host resources on restore and report incompatible snapshot schemas or behavioral assumptions clearly.

## Automatic quality outside the machine

D22 orders its objectives: preserve guest behavior, sustain intended speed and healthy audio with stable presentation/bounded latency, then maximize permitted quality. Full speed is a qualification target, not a promise on every device.

A small pure Rust host/session policy consumes explicit observations and capabilities. Keep guest speed, VI cadence, game-produced frames where observable, and host presentation rate separate. Identify waits and compilation; missing or stale metrics restrict decisions. The adapter validates and applies a requested change at a qualified boundary, then acknowledges its effective value and resource generation. Allow at most one trial in flight; cancel obsolete requests before application and ignore stale acknowledgements.

Use only supported, qualified optional controls. Live scale changes must preserve native/hidden/TMEM state, pending effects and visual history, with bounded transition and rollback cost. Otherwise select a qualified scale at launch. The policy must not alter guest clocks, cycle accounting, required synchronization/readbacks, accuracy, guest commands or execution runtime. Frontend-owned shaders and pacing remain frontend-owned. Audio callbacks never wait for a quality transition.

Use comparable observation windows, sustained pressure, hysteresis and slower recovery. Preserve manual bounds; keep disposable local startup hints separate from session adjustments and saved preferences. Reset trials on lifecycle/state changes and freeze unqualified speculative/replay adaptation. Explain an unmet target once no safe control can help. Operation and learning remain offline without automatic telemetry.

M0 defines the ownership seam only. M3 qualifies measurements and controls; M4-08 supplies policy after pacing exists; M4-05/M4-06 integrate Android/libretro; M5-04 supplies sustained evidence. Optional caches/AOT and live internal-resolution changes do not become baseline prerequisites.

## Investigation and evidence

Inspection is side-effect-free: a diagnostic peek is not a guest bus read. Materialize relevant JIT/renderer-held state at a documented comparison boundary without advancing guest behavior. Compare observable effects and ordering as well as registers/memory; a partial struct hash is not complete machine equality.

Begin with bounded execution, redistributable cases, explicit result states and reproducible commands. Add richer traces, checkpoint comparisons and reducers when useful evidence exists. Keep expensive tracing off by default and record truncation. Shared semantics demonstrate backend agreement, not independent hardware truth.

See the [full contracts and subsystem specifications](IMPLEMENTATION_PLAN.md#5-contracts-that-every-implementation-must-preserve), [dependency policy](DEPENDENCIES.md), and [development workflow](DEVELOPMENT.md).
