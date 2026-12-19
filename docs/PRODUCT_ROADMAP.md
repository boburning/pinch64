# Product roadmap

This roadmap supplements the [implementation plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages).
The plan owns scope and package IDs. Issues and [Project #3](https://github.com/users/boburning/projects/3)
own active work, status and acceptance. [Architecture](ARCHITECTURE.md) owns
boundaries, [testing](TESTING.md) owns evidence, and [ecosystem research](ECOSYSTEM.md)
records the upstream comparisons. This roadmap makes no compatibility or release claim.

## PC beta priorities

**Can a player install Pinch64, open a game offline, earn progress at normal
speed, quit, reopen and keep playing?** Test that journey on Windows and Linux
in the Slint replacement and in a real libretro frontend. Keep a result for each
path. Start from
the [same candidate and representative sessions](IMPLEMENTATION_PLAN.md#near-term-evidence-and-parallel-work)
while development continues. All [beta criteria](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria)
still apply, including accessible controls, local multiplayer and recovery.

| When work competes | What should change the next decision |
| --- | --- |
| Replace the desktop frontend | Follow the approved [Slint cutover](SLINT_MIGRATION.md) under #370. Stop new Qt UI, bridge, tooling and Qt-only qualification work; checkpoint active claims and preserve reusable work. Shared services and libretro continue independently. |
| Protect progress first | Resolve ambiguous media ownership, older states that can undo newer saves and unsafe upgrades before widening defaults. Players must be able to recover their cartridge and Pak progress. |
| Prove ordinary play | Start package, compatibility and sustained trials together. Follow the first failure from Open to the next session. A guest timing error that changes input, sound or rendering can outrank another speed improvement. |
| Improve execution in parallel | Follow [the time lost during play](IMPLEMENTATION_PLAN.md#gameplay-efficiency). Favor changes that help several games or make a larger improvement possible. Test the unchanged candidate on an unfamiliar engine and retain ordinary execution. |
| Expand after evidence | Qualify fixed native resolution and startup choices first. Spend on higher scales, live changes, shared images or additional platforms when they solve a measured problem and can preserve progress and guest behavior. |

The standalone preview announcement retains its installed-player criteria. On the
[installed Windows routes](https://github.com/boburning/pinch64/issues/1264#issuecomment-7790917686),
all three games slowed down and ran short of audio in demanding sections.
Recheck those sections with real playback after changes to
[execution and timing](IMPLEMENTATION_PLAN.md#gameplay-efficiency).
Keep [save, quit, reopen and play on](TESTING.md#ordinary-save-recovery-journey)
separate from restoring a snapshot. The [preview criteria](IMPLEMENTATION_PLAN.md#december-15-audit-follow-through)
and the combined PC beta retain their own scope. See the
[delivery sequence](#delivery-sequence) for longer-term work.

## Full-speed hardware goals

Aim for accurate, full-speed N64 play on increasingly modest PCs, including
systems with integrated graphics, and on handhelds and eventually mobile
devices. Intel N100-class hardware is a long-term aspiration.

Preserve console timing, including original slowdown. Seek enough headroom
for smooth play, responsive controls, reliable audio and optional enhancements.
Use measured bottlenecks and compatibility reports to choose representative
workloads and guide optimization. Base [hardware requirements](https://github.com/boburning/pinch64/issues/15)
on [sustained play](TESTING.md#player-experience-measurement-and-release-budgets)
with the installed player.

Compare Pinch64 builds to see how changes affect CPU time per guest second,
memory use, stalls and handheld power consumption. Measure [spare capacity](IMPLEMENTATION_PLAN.md#december-15-audit-follow-through)
separately from paced play. Use [external comparisons](TESTING.md#external-performance-comparisons)
only when they can inform a specific decision.

## Shared execution direction — December 10, 2026

D29/D30 make Pinch64-owned emulation, program analysis, recompilation and native
technology one long-term objective. Recovered knowledge should improve common
diagnostics and compilation; native work should return reusable behavior and
evidence to the machine. Preserve ordinary cartridge execution, arbitrary covered
RSP microcode, shared host services and the existing M0–M6 work-package owners.

The [unified execution sequence](IMPLEMENTATION_PLAN.md#unified-execution-delivery)
starts from current-cost evidence, useful mixed native regions and small
program-information consumers. Optional cache and known-code preparation remain
M3-08/09. M6-01 can begin diagnostic/offline analysis early and later qualify
broader discovery and cross-game recognition against the ordinary compiler.

The [fn64 comparison and experiments](IMPLEMENTATION_PLAN.md#fn64-follow-through)
prioritize fixes that help several games, controls that respond at the right
guest time and fewer stalls when entering a new scene. Test these on existing
routes. Keep ordinary offline launch available without prior play, analysis,
symbols or a prepared port. The Windows/Linux beta scope stays unchanged.

The [execution experiments](IMPLEMENTATION_PLAN.md#execution-research-priorities)
ask whether a new scene can start smoothly while the player keeps control.
Measure stalls and sound interruptions on first visit and replay against
the current player defaults. Test native CPU execution separately from
RSP improvements. Background compilation and learned hints remain optional.
Keep ordinary execution available for unknown or changed code and when
the host refuses compilation.

M6-02 now has three independently claimable stages: an equivalent native routine
(E17), an early authored timer/message/yield service with translated callbacks
(E18), and later native-game delivery followed by a second different-engine or
service-pattern game on the same shared implementation revision. The authored
experiment waits only for its consumed executable subset. A native service either
proves ordinary reference/IR continuation at every exposed boundary with native
substitutions disabled or gets a separately qualified runtime contract.

Measure reuse using withheld workloads, rejected near matches, changed game
revisions and compiler/timing upgrades. Record common implementation, per-game
data/adapters and maintenance, plus useful transfer in both directions between
machine observations and native work. No production backend, native runtime or
game support is claimed by this approval.

Slint integration, player controls, saves, audio/pacing, libretro and packaging
continue in parallel through existing M4/M5 owners. This direction adds no beta
gate, paid service, telemetry or additional-device prerequisite. D22 Auto keeps
its host-quality scope; a future separate native session requires explicit
content, feature and progress compatibility at launch.

## PPSSPP 2.0 follow-through — December 13, 2026

The [architecture-aware comparison](ECOSYSTEM.md#ppsspp-20-applicability) refines
two existing work items: a bounded generated native-comparison pilot under
M3-02/M5-01, and measurement of save/snapshot stalls under M4-03/M4-04 with the
actual standalone adapter. Preserve recorded Qt observations as the baseline and
qualify affected integration on Slint. Their [scope and acceptance](IMPLEMENTATION_PLAN.md#comparative-engineering-follow-through)
allow a narrow or deferred result when added machinery does not repay its cost.
They add no milestone or beta gate. Shared execution, conditional preparation and
native-service research, the renderer/frontend choices and existing enhancement
owners remain the applicable routes for the other lessons.

## Frontend direction — December 18, 2026

D13 now selects one integrated Slint desktop product. The approved
[big-bang plan](SLINT_MIGRATION.md) replaces the application C ABI and C++/QML
shell with a Slint-independent Rust player library and a Slint frontend crate.
[M4-09 / #370](https://github.com/boburning/pinch64/issues/370) owns the cutover;
M5-05 owns delivered packages and M4-05 later Android integration. Stop new
Qt-specific features, tooling, bridge expansion and qualification. Active claims
should checkpoint and hand off their reusable work instead of extending Qt.

The [future-work mapping](SLINT_MIGRATION.md#future-roadmap-work) applies this
direction to later player features and supporting plans as well. Generic
standalone UI tasks use Slint even when an older recommendation names Qt/QML.
Keep each feature's existing owner, priority and acceptance; later enhancements
remain later work. Shared services and other adapters continue independently.
Retire Qt-only engineering chores whose purpose disappears with the old frontend.

The [implemented Qt player](../frontend/qt/README.md) remains the frozen baseline
until replacement. It opens local cartridges, presents real renderer output,
and supports play, pause, progress and per-port controller/Pak choices. Preserve
its behavior, fixtures, published source and scoped evidence. Slint is planned,
not yet delivered. Current builds and CI remain available until their consumers
are replaced in the migration. SDL desktop and Kotlin Android diagnostics remain
available. See the [frontend stages](FRONTEND.md#delivery-through-existing-work-packages)
and [qualification record](TESTING.md#frontend-integration-qualification).
Optional library,
[RetroAchievements (M6-26)](https://github.com/boburning/pinch64/issues/973)
and online play remain M6 work.

The current Qt baseline uses the reference CPU, with
[native CPU comparison builds](../frontend/qt/README.md#build-and-stage)
available. On x86-64 the desktop, libretro and Qt builds default to
[compiled RSP blocks](EXECUTION_STRATEGY.md#rsp-block-compilation) for covered
work. Preserve the intended engine defaults through migration and record both
engines actually used when comparing builds. Existing Qt evidence does not
qualify Slint's native input, rendering, dialog or accessibility paths.

## Compressed cartridge loading

The PC standalone beta requires ZIP through ordinary Open, drag-and-drop and
positional launch. Open the only recognized cartridge automatically and offer
an explicit choice when several qualify. The shared host loader prepares the
canonical image before hardware and progress ownership are resolved. Local Open
works offline directly from the original file.

[M4-01 / #34](https://github.com/boburning/pinch64/issues/34) owns content
preparation and identity. [M4-09 / #370](https://github.com/boburning/pinch64/issues/370)
owns the player journey. [#591](https://github.com/boburning/pinch64/issues/591)
tracks ZIP and M5-05 repeats it from the shipped package. Keep [7-Zip / #590](https://github.com/boburning/pinch64/issues/590)
conditional on decoder integrity, solid-archive cost, cancellation, dependency
quality and resource limits. ZIP qualification can proceed independently.
GZIP remains a secondary candidate. Nested, encrypted and RAR archives are deferred. M6-19 owns optional archive discovery
and indexing. [Loading qualification](TESTING.md#compressed-cartridge-qualification)

## Image clarity in motion

Aim for readable text, recognizable distant objects and stable edges during
play on modern displays. Preserve the game's artwork, lighting and atmosphere.
A higher pixel count alone says little about these outcomes.

Start by [comparing the same scenes](TESTING.md#image-clarity-comparisons)
before and after desktop scaling. A useful improvement at native resolution
can reach the player while higher internal scales are still under study.
Keep [Original as the default appearance](ENHANCEMENTS.md#resolution-and-appearance).
Offer Enhanced as an optional candidate if it helps. Leave a future default
decision open to player evidence. Neither appearance activates game changes.

## Common enhancements — December 9, 2026

D28 approves the staged [enhancement roadmap](ENHANCEMENTS.md), which owns
per-feature scope and acceptance. Preserve correct baseline geometry and
supported game-native widescreen under existing M3/M4 owners. Keep resolution
and Auto qualification with their current packages. Optional display preferences,
speed controls and richer presentation add no initial-beta gate.

Expand M6-20 into independently deliverable visual controls, shader/texture-pack
pilots and capture, with interpolation/HDR/VRR evaluated separately. M6-19 keeps
verified content preparation; new [M6-25 #499](https://github.com/boburning/pinch64/issues/499)
plans scoped opt-in widescreen/FPS/control enhancements and cheats. Broad
compatibility and catalogs remain later work. The [delivery map](ENHANCEMENTS.md#delivery-map)
retains existing input, state, rewind, replay and libretro ownership. This is
approved planning; each capability still needs its own implementation evidence.

## Production artwork — December 9, 2026

Extend [M6-19 / #419](https://github.com/boburning/pinch64/issues/419) with the
[production artwork plan](ARTWORK.md). Begin with local images, explicit roles,
verified identity mappings and a small qualified libretro baseline/cache.
SteamGridDB is the preferred richer-art candidate once a supported access model
is established. Authenticated imports and additional providers follow evidenced
gaps; independent catalog corrections follow a useful first integration.

Keep matching, acquisition and cache policy in shared Rust host services; Slint
consumes local results. Preserve explicit overrides, offline cached art and
account-free direct Open. Catalog/artwork records cannot govern progress,
effective content or compatibility. The first pilot needs no always-on proxy,
paid capacity or whole-catalog mirror. Provider access and asset rights remain
qualification work. This stages optional M6 delivery without changing beta gates
or coupling the existing library, patch and capture slices.

## December 2026 baseline

This is a historical snapshot of [`7a20757`](https://github.com/boburning/pinch64/tree/7a20757f34ad2c96cac0a74524d89678bd71af70). See the [repository overview](../README.md) for implemented paths and
[Project #3](https://github.com/users/boburning/projects/3) for current status.
GitHub issues, milestones, Project fields and active PRs were inspected on
December 9. The initial capture contained 53 open and 24 closed issues,
75 visible Project cards and seven milestones. M0 was closed. M1 PC diagnostics had landed, with separate native
ARM64 and Android verification remaining on [#24](https://github.com/boburning/pinch64/issues/24).
The [current host scope](TESTING.md#current-host-verification-scope) continues to
govern PC progression.

| Area | Implementation and ownership at the audit |
| --- | --- |
| Machine | Cartridge boot, selected CIC/board configuration, 4/8 MiB configurations, interpreted CPU/RSP, executable CPU IR, incremental cache and device timing, and bounded field execution exist within modeled coverage. The checked-in [nemu64-test baseline](../conformance/nemu64-test/README.md) records 1,038 named pass entries and two blocked entries on its own pinned run. Its skip procedure and dependencies limit the claim. Retail observations remain scoped by scenario. [M2](IMPLEMENTATION_PLAN.md#m2--coherent-machine-and-reproducible-gameplay) remains in progress. |
| Acceleration and research | No production Cranelift path, persistent native cache, or static preparation. [#2](https://github.com/boburning/pinch64/issues/2) tracks guarded native execution and dependency acceptance. D18 selected paraLLEl-RSP as a comparator for M2. [#372](https://github.com/boburning/pinch64/pull/372) already integrated decompilation-assisted diagnosis and staged use of reusable code knowledge under D21. |
| Renderer and host | paraLLEl-RDP/Vulkan-backed headless and desktop work exists within test coverage. Libretro has an interim core-owned Vulkan device with a software video callback and frontend-owned save memory. Negotiated Vulkan, renderer-capable checkpoints, device timing and actual product pacing remain owned by M2–M4. |
| Persistence and input | Desktop can pass exact-size ordinary saves and one Pak by file. Libretro exposes a combined save-memory envelope. Desktop field scripts and M1 portable diagnostics exist. The current cartridge replay diagnostic can write to the supplied save paths. The renderer-backed cartridge snapshot, general save management, four-port product workflows, and product replay do not follow from those diagnostics. |
| Frontends | The audited repository contains the SDL3 desktop diagnostic and the Android M1 diagnostic shell. The then-current egui/Kotlin product choices were superseded by the December 9 Qt decision and now the approved December 18 Slint replacement; neither egui nor the Qt product frontend was implemented at this audit. M4-09 owns the product journey. The audit found no separate visual prototype in the repository or linked PRs, so visual fidelity and accessibility of a separate prototype remain unverified. |
| Concurrent delivery | Multiplayer [#415](https://github.com/boburning/pinch64/pull/415) and hardware/peripherals [#417](https://github.com/boburning/pinch64/pull/417) landed D24/D25 and own M6-03 through M6-17. They share machine restore, ports, timing, evidence and save ownership with this work. Player experience [#366](https://github.com/boburning/pinch64/pull/366), compatibility [#39](https://github.com/boburning/pinch64/issues/39), and recompilation [#2](https://github.com/boburning/pinch64/issues/2) retain their existing implementation owners. |

The subsequent [automatic hardware audit](HARDWARE_RESEARCH.md#pinch64-audit)
checks the integrated product, peripheral and multiplayer baseline against the
shared session and live backlog.

## What to demonstrate

Use M5-03's matched journey and M5-04's scoped baselines. Select budgets from
observed player impact, independent expectations, repeat variability and the
supported host. Use the same methodology for expansion claims on the affected
paths. Measure each pillar independently.

| Product pillar | Demonstration |
| --- | --- |
| Dependable defaults | Time clean-profile Open to usable output and first control response. Count required choices, restarts and workarounds. The declared default cohort needs zero technical per-title changes. Verify applicable memory, save hardware and per-port accessory defaults, with an intelligible recovery path when media or capabilities are missing. |
| Intelligent performance | For the first beta, qualify fixed native 1× under actual pacing ([D32](DECISIONS.md#d32-delivery-boundaries)). Once a release enables Auto, compare it with qualified fixed native settings under actual pacing. Report 1× guest progression, deadline and audio misses, latency, effective quality, transition costs and recovery. Admit a smaller set of controls when a transition cannot preserve the guest contract. |
| Modern execution | Run the same workload and observations through reference, IR and actual native execution. Attribute cold cost, coverage, guards/state transfer, fallback, tail stalls, memory and sustained benefit. Measure local preparation before crediting external hints. For D29/D30 expansion, demonstrate shared implementation on withheld workloads, rejected near matches, revision maintenance and feedback in both directions; scope separate-runtime product comparisons explicitly. |
| Preservation and player progress | Interrupt ordinary save commits and verify the last durable or complete new save. Restore unfinished guest work and compare continuation. For each claimed import, show progress on the exact revision after cold reload, byte-level reversibility where claimed, and original preservation. |
| Connected N64 ecosystem | Reproduce a hardware or homebrew issue with redistributable inputs and trace the first expected difference. Launch a supported content profile from an external frontend with the same identity/save owner. Count publicly reproducible compatibility observations by scenario and build. |
| Accessible, consistent usability | Observe a fresh evaluator completing Open, Play, Pause, Return and recovery with supported input and assistive technology. Record task completion, interventions and unusable focus or status transitions. Qualify per platform and frontend. |

## Delivery sequence

**Preserve now.** Use canonical effective content identity, explicit resolved
hardware configuration and a separate persistent save owner. Keep deterministic
inputs and confirmed effects at known guest boundaries. Avoid making paths,
display settings, compiler artifacts, a debug protocol or remote metadata part
of canonical guest state. Apply file and execution trust boundaries when their
owning paths are introduced. Existing M2/M3 and M4 packages can advance
independently wherever their consumed contracts already hold.

**Shared execution research.** Use the [early entry points](IMPLEMENTATION_PLAN.md#unified-execution-delivery)
for diagnosis, compiler improvements and authored native-service feasibility.
Whole-M5 closure, optional cache adoption and a production-JIT speedup are not
blanket research prerequisites. Later native-game and separate-runtime features
retain their applicable host, state, progress, output and distribution evidence.
Optional outcomes do not delay an independently qualified player release.

**Agent control and testing.** [M2-07](https://github.com/boburning/pinch64/issues/454)
adds local production-session control, observable completion and reproducible
failures from runnable slices. The [delivery map](AGENT_TESTING.md) assigns
virtual-controller extensions, isolated save/relaunch, semantic frontend actions,
actual output and platform evidence to existing M4/M5 owners. Reuse current
diagnostics and toolkit facilities. Qualify the packaged path separately; basic
agent operation does not depend on optional movie/debugger products or a toolkit
change.

**Useful gameplay reproductions.** Use prepared ordinary saves/Paks and recorded
routes to reach scenes that answer active engineering questions. This
[save-seeded work](TESTING.md#save-seeded-scenes) begins with runnable M2 workloads
under M5-01/M5-02, using existing production interfaces. Preserve source and
runtime evidence separately. Expand preparation or control helpers when they
remove a concrete obstacle. Follow the [recommended A–D development order](SAVE_FIXTURES.md#recommended-development-order)
when choosing between similarly useful, ready cases; an active defect or a
distinct behavior can move a later game forward. Tier completion adds no beta
gate or catalog prerequisite.

**Initial beta.** Use the existing M4/M5 owners for direct open, understandable
recovery, controller and keyboard basics, dependable native presentation and
audio, safe ordinary saves, frontend-owned libretro delivery, a scoped
compatibility inventory and verified packages. Ship default offline automatic
hardware configuration for the declared cartridge, memory, standard-controller,
Controller Pak and Rumble Pak scope through M4-01. Use the same resolution in
standalone and libretro, with their own presentation and ownership. Additional
protocols join as their existing M6 packages qualify them. Provide a documented launch
invocation when the standalone package exposes one. Test the actual shipped
path. The beta can ship without a library, converters for other emulators,
achievements, a replay editor, new graphics modes or an online service.

**Graphics reach.** Use the [platform strategy](GRAPHICS_STRATEGY.md#platform-strategy)
to extend individually qualified PC paths. Android has its own qualification.
Other device cohorts and renderer experiments follow demonstrated need.

**First mature release.** After beta, prioritize switcher migration (M6-18),
local content discovery, its small artwork pilot and verified patches (the
independent initial M6-19 slices), and
accessible controller/keyboard recovery (M6-23). Promote launch contracts and
one measured integration (M6-24) when built packages and user demand justify it.
The generated view of M5-02 evidence is delivered; follow the
[public-site sequence](#public-presence-and-release-delivery) for release
presentation and later community intake. Order adoption by evidence and available
maintenance ownership, without bundling these into a new release gate.

**Subsequent enhancements.** Stage richer presentation (M6-20), scoped game
enhancements and cheats (M6-25), RetroAchievements (M6-26), automatic
quality (M6-27), deterministic
user tooling (M6-21) and developer/homebrew workflows (M6-22) independently.
Run early diagnostic or source-research slices through current owners when they
help M2/M3. Gate user-facing features on the named restore, device, renderer,
host and distribution evidence for their actual use.

| Opportunity | Existing coverage and decision | First deliverable, cost and evidence |
| --- | --- | --- |
| A. Migration | M4-03 already owns persistence and restore. Adopt reversible software save interchange in M6-18. Physical adapters stay in M6-12. | Qualify a short list of exact source versions and medium types. Conversion is cheap compared with maintaining format fixtures and recovery behavior. Test both directions where lossless, conflict handling and cold game reload. |
| B. Library | M4-01 owns cartridge identity, ordinary content preparation and hardware detection. Adopt an optional local index and staged artwork in M6-19. | Recents, favorites, location repair, known revision and hardware hints, and direct open every time. Start with user folders, rebuildable indexes and the [local-art/libretro pilot](ARTWORK.md#delivery-sequence-and-ownership). Richer provider data follows qualified access and demonstrated value. Any archive indexing consumes the qualified loader. Add collections/play history only when the basic model and privacy controls hold. |
| C. Mods | D21 separates guest changes and hints. M6-19 owns verified patch preparation; D28 plans scoped game enhancements/cheats in M6-25 and texture-pack pilots in M6-20. | Exact base, ordered content recipe and derived identity. Qualify activation/removal, baseline recovery and state/replay/peer compatibility for the actual modification. Keep display-only preferences distinct from changed content. [Feature scope](ENHANCEMENTS.md) |
| D. AV | D07–D09, D22 and M3/M4 cover correctness, clocks, runtime limits and performance. Adopt predictable presentation and device recovery within existing scope. Stage richer output in M6-20. | Start from a measured native/filtered baseline with correct display geometry. Consider capture stage, aspect options, platform presentation and display simulation independently. Native memory effects, stable cadence, latency and first-use cost control acceptance. |
| E. Deterministic tools | M1/M2 diagnostics, M4-07 restore experiment and multiplayer share engine state. Adopt a versioned, opt-in input movie and verifier in M6-21 after shared checkpoints qualify. | Portable-within-scope start identity, all guest input events, first divergence, isolated effects and explicit build/compatibility scope. Add frame advance and overlays before editor, scripting or hardware replay. Treat community acceptance separately. |
| F. Developer experience | M2/M5 already have headless tests, IS-Viewer, a source-assisted investigation loop and independently authored cases. Adopt a supported homebrew recipe and investigate an existing debugger frontend in M6-22. | Start with one redistributable libdragon fixture and a deterministic headless failure/reproduction. Qualify symbol provenance/overlays and actual CPU debugging semantics before offering a debugger integration. RSP/RDP tooling follows proven demand. |
| G. Compatibility | M5-02 owns the machine-readable inventory and evidence levels. [#1106](https://github.com/boburning/pinch64/pull/1106) delivered its generated public view. | Keep scenario/build/backend history and published limitations. The [unattended survey](../tools/bench/README.md#survey-a-private-collection) can add title-level records, at Boots at most, for retail images the owner holds. Tie release summaries to their qualified observations and export minimal fields deliberately. A later moderated intake can nominate new cases; user reports carry their own provenance and do not raise evidence levels. |
| H. Trust | D02/D21, bounded diagnostic cases, dependency policy and private reporting are in place. Extend them through existing owners. | Set bounds before allocation and filesystem authority at open/commit. Verify failed inputs preserve active state and the last durable commit. Use focused format/property tests and optional local fuzzing when input surfaces warrant it. |
| I. Distribution | M5-05 owns packaging, recovery and the approved [Preview/Stable direction](#preview-and-stable-updates). | Qualify a portable Windows package, one Linux package and a separate libretro artifact within their tested envelopes. Stage update discovery and authenticated installation with preserved progress and recoverable failures. Keep Android qualification independent. |
| J. Integration | M4-09 owns standalone, M4-06 libretro, M5-05 shipped artifact behavior. Adopt a thin documented launch contract, then one M6-24 external pilot. | Validate argument passing, storage ownership, exit/focus return, paths and actionable failures. Publish a small versioned capability result only when a real consumer needs it. |
| K. Access and localization | M4-09 already owns keyboard, visible focus and legible errors. Retain the basic screen-reader/controller acceptance slice within M4-09 qualification. Stage deeper access and localization in M6-23. | Exercise real assistive technology and device navigation. Keep translated strings, remapping and host presentation outside the guest. The approved Slint cutover retains implemented behavior and qualifies its lifecycle, input and dependency boundaries; further access work stays with M6-23. |
| L. Sustainability | Existing shared agent policy, independent review, reproducible toolchain and native evidence rules are strong. Adopt only a small support and release handoff in existing docs. | A second maintainer should be able to rebuild, verify and recover from a release using repository instructions. Keep provider-specific credentials and ordinary workflow knowledge out of personal channels. |

Costs are relative. Save and patch conversion are small implementations with
high long-term format/fixture costs. Content browsing is moderate if metadata
and artwork stay bounded. Rendering modes, portable rollback, interactive debug,
mobile/store packaging, and full accessibility cross-host qualification cost
more because their support matrices and regressions remain after initial delivery.

## Public presence and release delivery

The [generated public site](https://boburning.github.io/pinch64/) presents the
project, recorded compatibility evidence and available application packages.
[#1101](https://github.com/boburning/pinch64/issues/1101) records initial delivery.
Keep status and acceptance on Issues and Project #3. Extend the site when
new evidence or a repeated player need justifies it.

| Trigger | Public-site outcome | Existing owner |
| --- | --- | --- |
| Now | Show what was checked for the selected edition and setup. Keep earlier results and shared links usable. Offer the source build until a published package qualifies. | M5-02 [#39](https://github.com/boburning/pinch64/issues/39) owns evidence. [#1242](https://github.com/boburning/pinch64/issues/1242) accepts browser emulation for mobile layout and touch checks for now. Summary review, screen reader checks and second browser sign-off remain separate. |
| Players compare coverage | Use the [release catalog and CSV](../tools/site/README.md#no-intro-release-catalog) to find untested editions and compare retail families. Preserve separate edition results and distinguish missing identity, missing evidence and known bad dumps. Add links to original games and more project filters when several modified projects have results. | #1242 with #39. |
| A comparable retest answers a player question | Explain the change in that game's history using both builds, the same checkpoint and the remaining limits. Distinguish a settings workaround from a fix. | #39 with the qualifying change. |
| A reproducible failure prevents startup | Consider a separate startup verdict only when reviewed evidence identifies the failing boundary for that edition and setup. | #39. |
| First published preview or replacement package | Follow the public link, match the archive to the approved digest and repeat the installed journey on each advertised target. Verify release-specific requirements, limitations, progress recovery and withdrawal behavior. | M5-05 [#41](https://github.com/boburning/pinch64/issues/41) with M4-09 [#370](https://github.com/boburning/pinch64/issues/370). |
| Playable or completion results support a useful choice | Generate collections from existing results when they answer a question the current filters miss. Omit empty or repetitive lists. | #1242 with #39. |
| Release qualification provides useful coverage | Summarize the release's tested builds, revisions, scenarios, hosts and limitations. Preserve contradictory observations. Base hardware advice on sustained installed play. | #39 with M5-04 [#15](https://github.com/boburning/pinch64/issues/15) and [#1264](https://github.com/boburning/pinch64/issues/1264). |
| Readers repeatedly struggle to find, load or share a result | Compare generated game pages with the existing list on the same reader tasks and devices. Proceed only if they improve those tasks and preserve old links and offline access. | Site maintainer with #39. |
| Recurring support problems or contributor demand | Improve canonical guidance from observed needs. Consider moderated community intake only with demand and maintenance ownership. | #41 owns release and support handoff. #39 owns evidence provenance. |

For now, keep GitHub Discussions disabled and use the
[existing question route](../README.md#questions-and-help). Reassess when inviting
outside preview feedback or when conversations become awkward in Issues. First
fix missing or hard-to-find guidance. A pilot needs a concrete conversational
purpose and a maintainer choosing best-effort attention. Start with **Help &
questions** (Q&A) for support; add **Ideas & feedback** only when exploratory
conversation is also a purpose. Releases retain announcements. This adds no
release gate, recurring automation or required support cadence.

Use the [existing publication and recovery procedure](../tools/site/README.md#publication-and-recovery).
Keep release claims traceable to their evidence. A site refresh does not qualify
a game or a package. Website enhancements add no beta prerequisite or new release
approval authority. Keep publication repair separate from emulator qualification.
Keep the compatibility view readable and usable offline. Retain static generation,
offline play, existing cost/privacy limits and one canonical source for each fact.
Add structure or services only for a demonstrated need within the project's
accepted constraints.

### Preview and Stable updates

The owner approved two distribution channels on December 18, 2026. Preview
offers eligible development or release-candidate builds; Stable offers a
specifically qualified release with declared support and limitations. Once
available, Stable is the ordinary download default and Preview is an explicit
choice. Keep the selected channel separate from the installed build identity.

Use `main` as the normal development integration branch. Create a versioned
`release/0.x` branch when a candidate needs stabilization or a supported series
needs maintenance while development continues. Retain it for that series'
supported life. Qualified tags identify releases; a separate branch is optional
when a tested `main` revision already suffices. Keep applicable fixes in ongoing
development and maintained releases.

Players should be able to discover updates, understand the changes and choose
when to install. Qualify automatic installation and recovery before offering
installation at the next launch. Preserve ordinary offline play and current
progress through unavailable updates, channel changes and application rollback.
Use the existing release record and website channel presentation. The
[M5-05 delivery stages](IMPLEMENTATION_PLAN.md#release-channels-and-updates)
own the remaining workflow, authenticity and recovery work; existing preview
announcement and beta criteria remain in force.

Keep delivery within the [**$0 upfront and recurring budget**](../CONTRIBUTING.md#files-privacy-costs-and-license).
After the Slint package exists, prove a maintained updater on that Windows
portable bundle; do not expand the frozen Qt delivery path.
AppImage is the preferred single Linux format for the Slint player in both
channels; retain the tarball until AppImage qualifies and reuse the updater
where it fits. Installers,
Flatpak and additional formats remain later options with demonstrated demand.
The [package and updater qualification](IMPLEMENTATION_PLAN.md#package-and-updater-qualification)
owns the bounded first upgrade proof and expansion of supported upgrade paths.

Keep authenticated updates, normal shutdown, newest progress and recovery as
requirements. Delegate installation to the maintained updater or native package
owner; libretro updates remain frontend-owned. Android's later baseline is a
release-signed direct APK, and Apple Silicon remains a no-fee feasibility track.
Their product acceptance and OS approval requirements stay separate from the PC
beta; no extra platform updater or distribution framework is scheduled now.

### Catalog maintenance and modified games

Keep evidence updates automatic through Pages. Refresh the DAT and check
project releases by hand when a report, test or release review needs it.
Only consider an update check if repeated manual work warrants one. Keep
the offline build and human review of changed identities.

- **Identity gaps (#34, #39).** Use [local identification](../tools/bench/README.md#check-one-cartridge-against-no-intro)
  or the survey's optional `--matches` when an authorized image is available.
  Prioritize gaps affecting a real test or report. Follow the Daikatana
  example for cleared associations. Bind them to the source fingerprint and
  a public observation. Recheck them and the [retail selection](../site/catalog/retail.md)
  after DAT changes. Keep private inputs and reports local. Move associations
  to a data file if repeated additions make the inline list awkward to review.
  Give 64DD and iQue their own catalogs when those platforms enter scope.
- **Modified games (#39).** [Smash Remix 2.0.1](https://github.com/JSsixtyfour/smashremix/releases/tag/2.0.1)
  has a repeatable CPU match. The next useful check is representative
  real-time play with audible host audio. Verify saves after reopening,
  physical controls and hardware rendering separately when available.
  Follow the [modified edition rules](TESTING.md#modified-games) for each
  exact build. Choose other projects by demand and behavior. Candidates
  include a translation with changed boot code, Mario Builder 64 editor and
  storage, and one fixed Ocarina of Time Randomizer seed with a save and reload.
  Keep versions under their project. Revisit a case on a relevant change.
- **Local library and patching (#419).** Reuse #34's runtime identity and
  keep unknown content launchable offline. When in-app preparation is needed,
  start with one verified exact-base BPS patch, preserving originals and
  testing separate saves and incompatible states with #36. Keep cheats
  under #499. If a modified game motivates reuse of native analysis, compare
  a held-out change with fresh execution and the reference path, including
  validation cost and safe fallback before sharing any derived work.

## Automatic player experience

D27 makes dependable automatic decisions part of the product, alongside
accuracy, performance, preservation, privacy, portability and maintainability.
Ordinary Open should identify the game's requirements, select a qualified
host configuration, make controls and presentation usable, show how progress
is protected, and surface available optional features. Explain exceptions in
terms of the player's next action. Give players reversible overrides where
they own the choice, without making technical setup a prerequisite.

| Stage | Decisions and delivery |
| --- | --- |
| M2/M3 | **Strengthen** shared machine behavior and exact compatibility evidence. **Investigate** dependency-aware GPU visibility, scanout deduplication, vector execution and resource reuse only on matched workloads. Use the experiment register and existing package owners where applicable. Device/driver capabilities and qualified renderer transitions feed D22. |
| M4 | **Adopt** the effective settings, bounded startup recovery and progress guarantees in the [architecture](ARCHITECTURE.md#automatic-player-decisions). **Strengthen** input defaults, clock/device recovery and the clean standalone journey. Establish a tested route to recover ordinary progress. Qualify continuation at its snapshot boundary. The first beta renders at fixed native 1× without Auto ([D32](DECISIONS.md#d32-delivery-boundaries)). Android adds its own device evidence later, and libretro keeps frontend authority. |
| M5 | **Strengthen** exact applicability, recovery and recommendation evidence under existing compatibility, comparison, sustained performance and release owners. Use the [qualification protocol](TESTING.md#automatic-behavior-qualification) for measurable scoped claims. |
| M6 | **Adopt** migration, optional local discovery and staged artwork within their existing packages. **Plan** D28's scoped visual and game-enhancement delivery; evaluate advanced presentation independently. **Investigate** D29/D30 analysis/native slices from their early entry points, and launcher interoperability/accessibility from their relevant workflows. Multiplayer stays gated by deterministic continuation and confirmed persistence, with optional assisted connections after LAN/direct. |
| Outside baseline | **Defer** extra renderer/driver distribution, VRR certification, extensive catalog/artwork aggregation beyond M6-19's qualified slices, broad enhancement/cheat catalogs and hardware-specific enhancements until their scoped pilots demonstrate value. **Reject** a competing governor, silent guest changes, unvalidated executable imports, automatic save reassignment, mandatory accounts or feeds, and public network exposure by default. |

The [Joey64 audit](JOEY64_RESEARCH.md) maps behaviors, evidence gaps and
historical failure cases to existing owners. The beta still follows the
declared PC desktop/libretro path and the existing milestone scope.

## Deferred and unsupported proposals

| Disposition | Proposal | Reason and reconsideration |
| --- | --- | --- |
| Unsupported | Cross-emulator snapshots and universal emulator format detection | Internal guest and host representations have distinct semantics. Preserve ordinary save interchange and scoped Pinch64 checkpoint compatibility. Consider a specific portable artifact only when both formats publish a meaningful continuation contract and independent evidence exists. |
| Unsupported | ROM/BIOS, mod, save or screenshot hosting and a mandatory account, telemetry or cloud sync | Local imports, ordinary user backups, existing distribution sites and deliberate sharing serve these workflows. Any change to the privacy or cost promise needs its own product decision. |
| Defer | RAR, encrypted or nested archives, general remote-library/HTML art scraping and bulk artwork mirrors, automatic cross-device conflict merging | M6-19's [supported-source artwork pilot](ARTWORK.md) is planned separately. Broader acquisition needs demonstrated value and qualified access/distribution rights. Binary save conflicts preserve both copies; a supported format-specific merge would need independent semantic evidence. |
| Defer | Automatic patch stacking, IPS/UPS/xdelta, broad texture-pack compatibility and native mod ABI | M6-19's exact-base pilot and M6-20's scoped pack workflow come first. Each added format/pack needs demand, bounded parsing and provenance. M6-25 owns scoped enhancement/cheat delivery; broad catalogs remain deferred. Native-port plugins belong to the separate runtime discussion. |
| Evaluate later | HDR, VRR certification, encoder/streaming suite and interpolation | M6-20 qualifies native cadence, display recovery and capture first; prefer existing capture tools. Evaluate advanced presentation by visual, latency and guest-behavior evidence. Scoped game-specific widescreen/FPS pilots are planned in M6-25, separate from interpolation. |
| Defer | Universal movies, cross-version deterministic guarantees, arbitrary remote scripting, TAS editor and hardware playback | Confirm deterministic observation and restore, establish a small movie scope and validate input-poll correspondence on actual hardware. Revisit after verified community use and agreed integrity rules. |
| Defer | Standalone RetroAchievements, managed online services, all package channels or platforms | [M6-26](https://github.com/boburning/pinch64/issues/973) qualifies supported libretro paths first for achievements, with standalone as a later optional stage. Respect the multiplayer decision for online delivery. Use official package channels only with a qualified build, support owner and sustainable obligations. |
| Defer | Additional complete product frontends beyond the approved Slint replacement | Complete the [single Slint cutover](SLINT_MIGRATION.md) and retire the active Qt product. Further platform-specific interfaces need a demonstrated limitation and their own qualification; do not maintain parallel complete desktop shells. [Decision checkpoint](FRONTEND.md#decision-checkpoint). |
| Unsupported | Per-title default fidelity workarounds, automatic native code imports or external executable plugins | Diagnose hardware behavior and use qualified fallback. Local D21 compilation can use verified descriptive hints within the existing pipeline. Behavior-changing enhancements require a separate decision and reproducible scope. |
