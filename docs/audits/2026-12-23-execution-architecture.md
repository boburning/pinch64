# Execution architecture — December 23, 2026

**Design direction, recorded at the owner's request.** On December 23, 2026 the
owner asked for the supplied review and the second review's adjustments to be
consolidated as the agreed architecture for prepared and native execution. The
owner has not reviewed this wording. It authorizes no work and changes no
[decision](../DECISIONS.md). [D29](../DECISIONS.md#d29-delivery-boundaries),
[D30](../DECISIONS.md#d30-delivery-boundaries) and [D33](../DECISIONS.md#d33-delivery-boundaries)
decide what may be built. The [architecture guide](../ARCHITECTURE.md) owns the
contracts, and where this record and the guide differ the guide applies until
it is changed.

It consolidates two inputs:

- An architecture review that the owner supplied, written with another AI
  assistant on December 22 against `9fff45a5`. It read documents and code and
  ran nothing.
- A review of it on December 23 by the session that wrote the
  [native builds proposal](2026-12-22-native-builds-proposal.md), against
  `a629e404` and the research branch of [#1838](https://github.com/boburning/pinch64/pull/1838)
  at `f0b88701`. It checked eight of the first review's claims about the code
  and each held. [Section 14](#14-what-was-checked) lists them.

Most of what follows the guide already says. Each section names the guide's
section and, where it adds something, says what is new. [Section 13](#13-where-the-two-inputs-differed)
lists where the inputs differed and the direction recorded for each.

## 1. Summary

- **One application, one runtime in charge of a session.** Preparation is
  optional. A game with nothing prepared still plays.
- **The game's own kernel is the base** for prepared execution. Replacing
  library services is a later experiment with its own contract.
- **A contract is not a technique.** What a session promises about timing,
  memory and interrupts is chosen at launch. Interpreting, compiling on demand
  and compiling ahead are ways to keep that promise, and none may change it.
- **Compiled code can stop and resume at every boundary the guest exposes.**
  The unit of compilation is free: a function, a loop or a region.
- **One owner for memory, devices and guest time.** A CPU engine borrows the
  machine. A renderer and a compiler worker never schedule the guest.
- **Knowledge about a game is a set of small records** with a source and a
  scope. Facts, prepared code, settings, native artifacts and evidence are
  different records. None is trusted by name alone.
- **Curated per-game data is optional.** It enters by the same checks as
  anything a tool derives.
- **Boundaries are built when a consumer needs them,** not ahead of one.
- **Coarse timing is qualified ahead of any player work,** alongside the
  factory test as D33 orders. It is the nearest gain and the one link no exact
  check covers.

## 2. What stays

| Foundation | Position |
| --- | --- |
| The Rust machine and its instance-owned state | Keep. It is the reference and the oracle |
| Reference CPU and RSP, and conformance coverage | Keep. Agreement between two engines that share semantics is not hardware evidence |
| The game's own kernel | The base for prepared execution |
| Slint and the Rust player service | Keep. Preparation and other runtimes reuse them |
| paraLLEl-RDP | Keep as the first renderer and the comparison for any other |
| Cranelift RSP compiler | Continue. It needs no code map and no whole-game build |
| Ordinary saves with one persistence owner | Keep. Progress survives a rejected build, a cleared cache and a change of engine |
| Headless tools and the compatibility inventory | Extend. A kit points to the inventory and adds no second rating |

The guide already permits separately qualified runtimes with their own live
layout and scheduler ([product and host boundary](../ARCHITECTURE.md#product-and-host-boundary)).
It requires no universal IR ([ownership](../ARCHITECTURE.md#ownership)), and
[D29](../DECISIONS.md#d29-delivery-boundaries) requires no plugin framework or
second permanent engine. That restraint stays.

## 3. Structure

These are responsibilities, not crates.

| Layer | Owns | Must not |
| --- | --- | --- |
| Adapters: Slint, headless, libretro | Windows, files, input and audio devices, presentation | Fork machine behavior. Libretro keeps its frontend's pacing and save rules |
| Session services and launch plan | Commands, progress, output delivery, cancellation, lifecycle, which runtime and contract a launch uses | Schedule the guest |
| The active runtime | Guest execution and the order of events under one contract | Change contract while a session runs, unless a conversion was proved |
| CPU and RSP engines | Running instructions inside the runtime's contract | Own a second copy of memory or a device model |
| Memory, devices and guest time | The authoritative state | Depend on a compiler, a GPU or a window |
| Rendering and timed output | Drawing, publication of guest-visible effects, scan-out | Choose guest time or interrupt order |
| Analysis and optional curation | Program facts with their source | Act as guest behavior |
| Preparation and the artifact cache | Disposable prepared code | Be needed for a game to launch |

## 4. Contract and technique

**Already in the guide:** selection among equivalent implementations is distinct
from switching runtimes, compilation cannot redefine guest effects or timing, and
a timing-contract change can invalidate code whose bytes match
([execution strategy selection](../ARCHITECTURE.md#execution-strategy-selection),
[code lifetime](../ARCHITECTURE.md#shared-compiler-and-code-lifetime)).

**New here:** the names, and one rule for the coarse contract.

| Concept | Examples | Chosen |
| --- | --- | --- |
| Execution contract | Exact, which is the ordinary machine. A qualified coarse contract | At launch, or by a conversion that was proved |
| CPU technique | Interpreter, regions compiled on demand, functions or regions compiled ahead | At safe boundaries inside the contract |
| RSP technique | Interpreter, compiled blocks or regions | At safe boundaries inside its own semantics and schedule |
| Presentation policy | Pacing, buffering, image delivery | By the host, with guest behavior unchanged |
| Behavioral configuration | A timing setting, a replaced kernel service, a renderer that changes what the guest sees, a patch | By explicit qualification, per game |

- More compiled code never changes how many ticks an instruction costs, when an
  interrupt is sampled or whether an access makes the devices catch up.
- The coarse contract on the research branch charges two ticks for an
  instruction the engine runs and the reference step's own cost for one that
  returns to the core. **Which instructions fall in each class is part of the
  contract, with a version.** An emitter that could run more of them inline
  still charges and orders them as the contract says.
- Exact stays the default. The owner intends coarse timing only as a named,
  opt-in mode. It needs its gate's result and then the owner's recorded
  approval, as D33 says. D23 does not allow it today. (Decided on December 28:
  [D34](../DECISIONS.md#d34-delivery-boundaries).)
- Fallback between compiled and interpreted code stays inside the active
  contract. Automatic quality control never selects a contract.
- No promise that one coarse contract suits every title. Launch resolution
  must be able to refuse a game or give it another configuration.

## 5. Resumable CPU execution

**Already in the guide:** guest call and return need not match a host stack,
every exposed boundary has a valid guest continuation, unknown targets fall
back before an invalid effect, and a snapshot stays usable without compiled
artifacts ([code lifetime](../ARCHITECTURE.md#shared-compiler-and-code-lifetime),
[execution strategy selection](../ARCHITECTURE.md#execution-strategy-selection),
[continuation before adoption](../TESTING.md#native-continuation-before-adoption)).

**New here:** the consequence for whole functions, and the cases to prove.

The game's own kernel takes an exception at any instruction, switches guest
threads and resumes at a saved PC. So whole-function compilation is an
optimization and cannot dictate an ordinary host call stack. A CPU engine takes
a bounded request and returns a reason for stopping with enough state for the
runtime to go on. The existing `RunRequest` and `ExecutionExit` are the model.

1. **Explicit resume location:** PC, branch and delay-slot state, and the
   control state that matters.
2. **Bounded execution:** event, memory-observation, exception and requested
   stops are respected.
3. **Explicit partial progress:** a finished prefix is not repeated after
   fallback, and an unfinished effect is not lost.
4. **Qualified entries:** a resumed PC that is no prepared entry runs through
   the compatible interpreter.
5. **Host state can be rebuilt:** values may live in host registers inside a
   region and are written back at exposed boundaries.
6. **The unit is free:** functions, loops or larger regions, wherever they pay
   without weakening the points above.

The cases a prepared CPU path has to show before it is adopted: a timer or
exception entry, a return to a resume PC that is no function entry, an unknown
indirect target that runs interpreted and returns to compiled code, and a
checkpoint that continues with the compiled code withheld. Pending device
effects and delay-slot state are part of each.

- Ahead-of-time and just-in-time say when code is compiled. Function and
  region say what. Both consume the same contract and the same rules for code
  visibility and safe publication.
- The code generator is chosen by measured fit: correctness, resumability,
  preparation time, paced benefit, host portability and upkeep. The earlier
  CPU path's weak speed result does not settle it, and neither does the appeal
  of whole functions.
- No universal IR across CPU, RSP, services and rendering. CPU and RSP may
  share allocation, job scheduling and diagnostics.
- The guest kernel may stay interpreted at first. A high compiled share is a
  diagnostic and not a product result.
- A replaced kernel service that can rebuild ordinary guest continuation at
  every exposed boundary is qualified inside the contract. One whose state
  lives outside it is a separate runtime contract, as D30 says. It first shows
  a benefit that pays for its service, callback, scheduler and snapshot duties.

The proposal's CPU switch says "whole functions compiled ahead of time". Phase
A stays as written, including its measure of instructions that ran inside a
compiled mapped function. For later work a whole function is one unit among
those above.

## 6. One authority for memory, scheduling and effects

**Already in the guide:** the four identities of code, fetch visibility, publication, links and retirement
([code lifetime](../ARCHITECTURE.md#shared-compiler-and-code-lifetime),
[memory, code and execution](../ARCHITECTURE.md#memory-code-and-execution)).

- In the base runtime `Machine` stays the one owner of memory, devices, guest
  time, pending transfers and RSP state. The CPU engine borrows it.
- CPU and RSP execution stay separate responsibilities even behind one
  internal interface. Their clocks, local memory, vector state and DMA rules
  differ.
- A ROM digest and a virtual address do not identify executable code. Exact
  and the coarse contract differ here: under Exact a RAM write need not change
  what the instruction cache shows, and under coherent memory it does. The
  execution owner applies its own rule before entering code.
- Background jobs take immutable inputs and are checked again when published.
  Code is retired only when no active reference or direct link can reach it.
- No general message bus on the instruction or RAM path. Abstraction goes at
  session, region, device-observation and renderer boundaries.

## 7. Program knowledge

**Already in the guide:** the authority of each kind of information, bounded
records and no trust in names or observed edges
([research inputs and prepared code](../ARCHITECTURE.md#research-inputs-and-prepared-code)).

**New here:** five records kept apart, and how the proposal's terms map to them.

| Record | Contains | Authority |
| --- | --- | --- |
| Program fact | Code span, mapping, candidate entry, edge, relocation, origin | Evidence for diagnosis, discovery or a validated translation |
| Prepared guest representation | What one translator consumes | Valid only for its stated inputs and assumptions |
| Game configuration | Requested timing, renderer and patch choices, and where they apply | A proposed launch configuration, to be qualified |
| Native artifact | Host code or another generated object | Disposable output of this installation's trusted preparation |
| Verification record | Build, contract, content, route, host, configuration and result | Evidence for one scoped claim |

- The proposal's **code map** is a set of program facts. Its **kit** is a game
  configuration with the verification record of each switch. A kit has no
  single "verified" flag.
- A fact carries: exact content identity, the code bytes and mappings it
  covers, whether it is observed, inferred or validated, its source and how it
  was obtained, known entries, edges and relocations, and when it stops
  applying.
- Observed sets of indirect targets stay open. A name never authorizes a
  replacement.
- The existing code record is an observation source and no function map. The
  ELF symbol reader is diagnostic. N64Recomp's symbol format is an import and
  export view, and internal facts also carry loaded generation and source.
- Invalidation follows what a record depends on. A compiler change voids native
  code and leaves facts. A timing change voids behavior evidence with every
  byte the same. Coarse version epochs are enough until rebuilding is a
  measured problem.
- Rejected observations and their reasons are kept as development evidence.
- Start with bounded local records. No hosted database or stable external
  analysis interface.

**Curation.** Reviewed manual facts, facts a tool infers, facts learned from
execution and permitted imports pass the same validation. Each is scoped to an
exact revision. What a manual fact added is recorded apart from the automatic
result, so its value and cost can be seen, as the proposal's
[curated data rules](2026-12-22-native-builds-proposal.md#curated-data-and-a-finite-catalogue)
require. No catalogue, complete map or published map is a prerequisite for
ordinary play, compiler research or renderer work.

## 8. Preparation

**Already in the guide:** bounded resources, visible progress, cancellation,
validated publication and no installed compiler or per-game project for a
player ([prepared native runtime](../ARCHITECTURE.md#prepared-native-runtime)).

The product flow, in order: identify content through the existing loader,
resolve a supported launch configuration, reuse valid local facts and
artifacts, run interpreted where prepared work is missing, prepare more within
a budget, and publish only results whose inputs still hold.

- Heavy discovery stays an explicit Prepare step until its cost and benefit
  justify doing it unasked. A partial map is useful.
- The application needs no external compiler, agent, key or online service.
  Agent-assisted bring-up is development work. Product preparation is a
  deterministic local process that a player can cancel and repeat.
- Preparation does not hold save locks. Outputs commit atomically, a cancelled
  run keeps earlier data, and clearing the cache leaves saves and settings.
- Foreground play has priority over background compilation. The measure is
  total cost to the player, not less work in the execution loop.
- A digest identifies a cached artifact and detects damage. It does not make
  untrusted native code safe.

## 9. Session interface

**Already in the guide:** the player's `Active` state owns a concrete
`CartridgeSession`, which owns `Machine` and the renderer, and product
interfaces are extracted for what a gameplay proof actually consumes
([prepared native runtime](../ARCHITECTURE.md#prepared-native-runtime)).

**Direction here:** the base runtime needs no new session interface. On the
research branch it runs inside `Machine`, so the session that owns the machine
already owns it. It still needs runtime identity, contract version and
qualified capabilities exposed to launch, progress, reports and controls, as
the guide requires.

Build the interface when a runtime that is not that machine exists, for
example one with replaced kernel services. It would then expose only this:

- Advance a bounded amount and report the stop and the output.
- Take controller changes at the declared boundary.
- Drain timestamped audio and frames.
- Pause, reset, stop and report failures.
- Report progress and hand save changes to the existing persistence owner.
- Capture and restore checkpoints where supported.
- Name the runtime, its effective configuration and its capabilities.

An enum or a small internal trait is enough. No plugin loading, service
discovery or public backend interface. Runtime-specific diagnostics stay behind
a diagnostic interface. A result from a retired session never changes its
replacement.

## 10. Graphics boundary

**Already in the guide:** input versions, publication before the guest
observes, no early guest effects from GPU completion, and quiescing old work
on restore ([graphics, restore and persistence](../ARCHITECTURE.md#graphics-restore-and-persistence)).

**New here:** the four parts to separate before a second renderer. Today the
host renderer is specific to paraLLEl-RDP and takes the machine mutably to
synchronize memory, advance pending drawing and publish results. That is
coupling, not a known fault.

1. Capture of guest commands and inputs.
2. GPU submission and host resources.
3. Publication of guest-visible memory and state.
4. VI scan-out and host presentation.

- The runtime decides when the guest advances and when output must exist. A
  renderer reports dependencies and readiness.
- Keep today's batching. Separating the parts is no reason to flush every
  command or copy all of RAM.
- Handing a native image to Slint is a separate optimization that needs its
  own device, ownership, thread and recovery proof. The CPU copy stays as the
  fallback.
- A display-list renderer is optional. It adds a boundary above RDP commands
  and starts from one measured useful case.
- A renderer is chosen at launch. Mixing renderers task by task needs its own
  shared-state proof and is not the fallback.

## 11. Saves, checkpoints and fallback

**Already in the guide:** saves are distinct from snapshots, each adapter has
one persistence owner, and host resources are rebuilt on restore
([graphics, restore and persistence](../ARCHITECTURE.md#graphics-restore-and-persistence)).

Ordinary saves are durable user data. A checkpoint describes one timeline
under one runtime and state schema. Prepared code and GPU objects are
disposable. A checkpoint captures CPU and RSP state and memory, guest time and
pending device work, the active contract and configuration, guest-visible
renderer state and any service state needed to resume. A restored checkpoint
never needs its old compiled cache. Runtime-specific, build-bound checkpoints
are enough for early qualification, as [D31](../DECISIONS.md#d31-delivery-boundaries) allows.

| Situation | Valid response |
| --- | --- |
| A compiled region is missing or rejected under the same contract | Continue in the compatible interpreter before any invalid effect |
| A runtime, renderer or configuration is unsupported before launch | Choose a supported configuration, or refuse and say why |
| A running session needs a different contract | A conversion that was proved, or a restart from ordinary saves |

"Fallback exists" does not mean any switch can be turned off in mid-game. One
direction already happens in every run of the research runtime: the boot ROM
runs on the unchanged core, and the runtime takes over at the game's first
instruction from RDRAM. No coarse-to-Exact conversion exists on the branch.
This record infers, untested, that it would have to invent state the coarse
contract does not keep, such as cache contents and the FPU Inexact flag.

## 12. Evidence

**Already in the guide and the proposal:** compiled code against interpreted
code is an exact check, anything that changes timing, the kernel, the picture
or the game is a route comparison, and evidence names its ROM, configuration,
build, route and host.

| Question | Evidence |
| --- | --- |
| Does compiled execution keep this contract? | Differential fixtures and replay, architectural state, ordered accesses and effects, code invalidation and fallback |
| Does a changed contract keep the game's behavior? | Declared actions in play, temporal invariants, audio, pictures and saves |
| Is the result useful to a player? | Cold and warm launch, preparation cost, paced delivery, audio health, latency, lifecycle and sustained behavior on a host |
| Is the reference itself right? | Independent conformance material and hardware evidence |

- The coarse interpreter is the baseline for coarse compiled code. Exact is a
  separate behavioral comparison. Internal hashes are not expected to match
  across contracts.
- **A replay checks both directions.** Feeding recorded reads and interrupts
  and comparing RAM and registers misses a wrong write to a device register.
  A complete check also compares each access the engine issues: its address,
  width, value and order. A live route follows, because injected inputs can
  hide a broken live dependency.
- Useful measures: emulation-thread CPU time, wall time spent waiting, paced
  frame tails, audio gaps, preparation cost, memory and first-use behavior.

The owner left the factory test as written on December 23. Its replay compares
RAM and registers at each checkpoint and then the final state of a live run.
The two-direction point is a note for whoever builds that replay. It is not a
change to phase A.

## 13. Where the two inputs differed

| Point | The supplied review | Direction recorded |
| --- | --- | --- |
| Whether the work is worth doing | Qualitative acceptance for six packages, with no thresholds or stop rules | D33's two gates decide: the [factory test](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test) and the [base runtime's gate](2026-12-22-native-builds-proposal.md#7-the-base-runtime). This record adds none |
| Qualifying coarse timing | Assumed done before its player package | Ahead of any player work, alongside the factory test as D33 orders. It is the base runtime's gate and the nearest gain |
| When compiled CPU work happens | Second package. Graphics is a later package, to be measured and improved independently | Inside the factory test's native-build question. Beyond that, behind graphics work, an order the owner confirmed on December 23 after the split on a hardware GPU. The CPU interpreter measured 18–35% of that thread with a software GPU, and 27–36% on a Steam Deck |
| Session interface | Extract before integrating another runtime | Only when a runtime that is not `Machine` exists. [Section 9](#9-session-interface) |
| Unit of compilation | Free, with resumability required | Adopted. The proposal's "whole functions" is one unit among others |
| Replay | Check both directions | Adopted as design. The factory test is unchanged for now |
| Records | Five kept apart, no single flag | Adopted. [Section 7](#7-program-knowledge) maps the proposal's kit and code map onto them |
| Curation | Optional, never a prerequisite | Same as the proposal's curated data rules |

**Order of work.** The supplied review's packages are not a schedule. D33
authorizes two things, as headless research: the factory test and the base
runtime's gate. It also bounds one experiment on the publishing wait, in row E
below. Against that:

| Package in the supplied review | Standing |
| --- | --- |
| A. Contracts and ownership made concrete | Small. The classification in [section 4](#4-contract-and-technique) belongs with work on the base runtime's gate |
| B. Resumable prepared CPU execution | The factory test's native-build question exercises interrupts and resumed threads in its replay and live run. The checkpoint with compiled code withheld is not in that question and is not added. No separate start |
| C. Knowledge connected to one consumer | The factory test's code map is that consumer |
| D. The runtime in the player | Not authorized. It needs the gate's result and the owner's approval of coarse timing. On December 28 the owner approved the base runtime as the first beta's standalone default. [D34](../DECISIONS.md#d34-delivery-boundaries) sets the project's policy for moves between the engines during play |
| E. Graphics and output measured and improved | A Steam Deck session reported the split on December 23, and the proposal's [section 5](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test) records it. The owner then confirmed the order of graphics work before CPU work, as [D33](../DECISIONS.md#d33-delivery-boundaries) records. D33 also bounds one research-only experiment on the publishing wait, whose result section 5 records. The owner then parked it. Any other improvement, and adopting that one, needs its own decision |
| F. More games, profiles, platforms and enhancements | Not authorized. Phases B to E of the proposal cover it |

**Deferred.** Whole functions ahead of time as the only unit. A universal IR.
A plugin interface or externally loaded game plugins. A service-replacement
runtime without a measured benefit and a continuation proof; phase A's one
trial of the kernel switch in its outcome table is unchanged. Switching
contracts during play (D34 now covers this for the base runtime). Universal checkpoint compatibility. Arbitrary
combinations of timing, kernel, renderer and patch switches. Published code
maps. A mandatory catalogue or complete map. Removing the frozen native CPU
path before the code generator comparison. Replacing Slint or paraLLEl-RDP for
this work.

## 14. What was checked

Checked on December 23 against `a629e404`, and the research branch at
`f0b88701` for the last one:

- The player's `Active` state holds the session, and `CartridgeSession` holds
  `Machine` and the renderer.
- The host renderer's synchronize, complete and publish paths take the machine
  mutably.
- Slint's frame conversion copies CPU pixels into a `SharedPixelBuffer`.
- `RunRequest` carries a stop PC, an instruction budget and an event deadline,
  and `ExecutionExit` names why execution stopped.
- The code record documents a fill as fetched code and not as proof that each
  word retired.
- The ELF symbol reader states that it changes nothing in execution.
- The guide already holds the ownership, code lifetime, research input and
  prepared runtime rules that this record cites.
- The research runtime charges two ticks for an instruction it runs and the
  reference step's cost otherwise, keeps all guest state in `Machine`, and
  takes over after the boot ROM.

Not checked: the supplied review's remaining source links, its remark on
libretro image types, and the Steam Deck pacing evidence it cites. Nothing was
built or run for this record. The figures it quotes come from the proposal's
[section 5](2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test),
with the limits stated there.
