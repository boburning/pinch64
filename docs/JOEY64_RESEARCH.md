# Joey64 automation and player experience audit

Reviewed December 9, 2026. Pinch64's [automation contract](ARCHITECTURE.md#automatic-player-decisions),
[roadmap](PRODUCT_ROADMAP.md#automatic-player-experience) and
[qualification protocol](TESTING.md#automatic-behavior-qualification) own delivery.
The [hardware audit](HARDWARE_RESEARCH.md) owns automatic cartridge and
peripheral selection, including interpretation and provenance of accessory
rules. This audit uses its results at launch, input, persistence and
multiplayer boundaries.

## Revisions and evidence

| Evidence | Identifiable revision and scope |
| --- | --- |
| Joey64 Android frontend and native libretro host | App main `fab37cc9e386797db19f2d62d8068ca1ec3df150`. App tag v0.2.14 resolves to `415f089587b584c13261b9bca54f292a78b98b28`. The tag pins a concrete binary source in `core-version.txt`. [App tree][app] · [Release and checksum][release] · [Bundle record][bundle] |
| Joey64 libretro core | Core main `cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba`. The shipped v0.2.14 core is `8335df12fb0072a479bbbc34190ee9d21a87f312`. Main contains later DMA, texture and driver fixes. The app main bundle record still names the shipped core, so the two audited main revisions are independent source observations. Confirm the app and actual bundled core together before a runtime comparison. [Core tree][core] · [Shipped core][core-release] · [App main bundle record][main-bundle] |
| Published data and audits | `joey64-data` main `6a113d7e75f3954385cfa3596023011077f145ff` and release feed `8af5dc66cbeb0522d514180ca2b9e7b1f65bf493`. App Audit 4 reviews an earlier November base, and its fixes table records mixed static and device checks. December releases supply additional reports and fixes. [Data sources][data] · [Release feed][data-feed] · [Audit 4][audit] · [Audit fixes][fixes] · [Release history][history] |
| Pinch64 | Initial review at `32dcc2211930db871b21c77cedb23844b9aa6b4d`. The source implements normalized cartridge SHA-256, modeled machine subsets and diagnostic desktop/libretro/Android paths. Cart SRAM/EEPROM/FlashRAM and standard Controller Pak behavior have scoped tests. Direct cartridge execution and selected graphical, audio and restore paths have authored evidence. The end-to-end configuration, save recovery, adaptive policy and player workflows below are roadmap work. [Baseline tree][pinch] · [Project #3][project] |

The app is Android ARM64 with a dedicated libretro host for a modified Mupen64Plus-Next
core. Pinch64 uses one explicit, instance-owned Rust machine with host adapters
and an embedded paraLLEl-RDP integration. Core options, environment variables,
signals, native driver hooks and memory assumptions from the fork need fresh
evaluation at Pinch64's contracts. The public upstream tracker distinguishes
revisions read from changes actually ported. Some historical investigations and
raw test artifacts are referenced in a private notes repository. This audit uses
public source, release evidence, public issue history and the explicit checks
recorded here. [Joey64 core ancestry][core-readme] · [Upstream tracker][upstreams] · [Engineering notes][notes]

Source inspection establishes implementation paths and fixture coverage.
Joey64's public compatibility results, test counts and device measurements
are reports by its maintainers. Static checks and independently rerun
diagnostics have the narrower scope stated with their results below. This
audit ran no retail workload or physical Android, PC AV or VRR qualification.
Recommendations apply to Pinch64's existing platform and beta boundaries.

### Test and measurement infrastructure

The app has JVM cases for driver ranking, settings, recovery, controller
profiles, bounded archives and other host logic. Native code carries development
switches for paced and uncapped A/B trials, state staging, fake black frames,
swapchain/start failures, audio stalls, capture and hitch diagnostics.
Release builds check bundled content and record core identity. The app's public
Actions workflow handles release announcements. A separate Rooms and Reports
suite checks optional Workers. Core carries upstream regression tools and RSP
differential probes, and the data repo generates a compatibility page and
reviewed feed revisions. Independently ran each Worker’s `npm test` with Node
24.22.3 at the app revision. Rooms passed 12 tests and Reports passed 74. Those
checks exercise local fixtures and storage doubles. Android discovery,
transport, gameplay and deployed service behavior remain outside that result.
See the core section for the independently rerun DMA harness. [App tests][tests] ·
[Build checks][build] · [App workflows][workflows] · [Core tests][core-tests] ·
[Benchmark and release notes][notes] · [Compatibility data and generator][data]

The short lists and a boot-or-output pass can catch broad regressions cheaply.
They do not establish sustained gameplay correctness across every path.
The public compatibility dataset distinguishes Runs, Starts, Broken, Not a
game and Not checked yet and includes manually authored notes and scoped
handheld results. Pinch64 should use [scenario and evidence history](TESTING.md#compatibility-evidence-levels),
authored reproductions and measured physical-host cohorts in M5-01 through
M5-04. Keep exact build, device, content, settings, cache state and test duration
with every reported comparison. [Compatibility source][compat] · [Comparator baseline](ECOSYSTEM.md#primary-source-comparison)

## Device profiles, startup and sustained quality

| Joey64 behavior and evidence | Pinch64 coverage and disposition |
| --- | --- |
| **Detect and select.** The host probes Vulkan vendor/name, driver and features, KGSL name when present, CPU capabilities and core topology, SDK and page size. It combines a measured GPU-family chain, driver capability, exact per-game exceptions, runtime feature prerequisites and user or developer overrides. The system driver, bundled Turnip/PanVK or patched vendor alternatives, and user-provided drivers are different candidates. Auto can select GLES GLideN64 where parallel-RDP fails prerequisites or is known unsuitable. Marketing-name normalization itself needed the later A635 fix. [Start resolver][start-gpu] · [Device rules][gpu-rules] · [A635 follow-up][a635] | **Strengthen M3-04/M4-08.** Existing D08 and D22 qualify required capabilities and a safe native start. Prefer queried features, limits and known driver/build identity to model names. Record unknown/denied capability and one tested fallback where available. M4-01 supplies guest requirements. M4-08 owns host startup selection. |
| **Bound a failed start.** Initial probes, failed explicit picks, failed swapchains and startup/no-picture trials have distinct paths. Trials mark the pending attempt and clear it on progress or recognized content failure. One title can demote its own setting before multiple failures affect the device-wide choice. Retry vocabulary and visible reasons aid recovery. The app excludes shader-build time from parts of its no-picture heuristic and bounds the wait for dark output. A detected nonblack picture is a heuristic. A valid dark scene, process kill, surface loss and incompatible content can look alike without independent signals. [Failure/restart handling][gpu-watch] · [Trial state][gpu-rules] · [Swapchain failed-pick fix][swap-fix] | **Adopt within M4-08/M4-09.** Use structured failure stages and adapter health, known safe startup and finite distinct attempts, with an actionable stop. A first displayed frame is presentation evidence only. Preserve manual intent and progress through automatic fallback, warn when a requested option cannot apply, and offer a test/reset after context changes. |
| **Remember and revalidate.** The trial and speed keys scope records by install update time and system GPU probe text. There are per-title outcomes and per-resolution speed samples. Unknown devices can carry a previously successful alternative forward under a narrower condition. Tested GPU families usually use the published local rule. Known good, failed-to-initialize, slow, and interrupted speed trial outcomes take different paths. [Trial state][gpu-rules] · [Performance learning][gpu-speed] · [Startup integration][start-gpu] | **Strengthen M4-08.** Bind advisory evidence to applicable app/core/backend policy, actual hardware/driver and runtime capability identity, profile, and workload/scale when material. Separate confirmed incompatibility from suspicion, user quit and transient interruption. Revalidate on meaningful changes, including changed control capability, and keep manual preferences independent. |
| **Learn cost during play.** On untested GPUs with Auto, `GpuSpeed` collects per-ROM run counts, play time and average host work under ordinary gameplay. It can try another driver on a later launch and compare samples, or start from a remotely generated GPU ranking. This changes the driver at startup, with measurement during the session. Different scenes, temperature and instrumentation can confound the averages. The remote ranking derives from opt-in sessions and has additional selection bias. [Trial measurements][gpu-speed] · [Rank feed][gpu-order] · [Ranking generator][ranking] | **Strengthen** existing local D22 hints with comparable windows, a single bounded trial, adverse-outcome accounting, slow recovery and discard/reset. **Reject** a telemetry-trained dependency, remote rule authority and background driver downloads for default play. |
| **Resolution and rendering budget.** The app defaults to native, constrains available upscales by driver/GPU and storage-buffer range, and explains slower settings. In fast-forward it can lower scale in response to missed speed after excluding shader-compilation intervals and restore the selected scale on exit. Its optional frame-skip modes, fast-forward sync changes and tuned core options can affect guest behavior. The public code audited gives no comparable general 1× live-quality governor. [App cap][scale-cap] · [Fast-forward policy][ff] · [Core settings][gpu-rules] · [Release][release] | **Strengthen M3-05/M4-08/E16.** Use backend-advertised scales and qualified host controls. Verify native state and visual feedback history at live transitions, otherwise keep startup-only control. D22 already separates CPU/RSP cost, compile, pipeline, GPU work/waits and AV pressure. **Reject** modifying accuracy, guest work, clocks, or required sync as an automatic response. |
| **Scheduling, power and thermals.** The host pins emulation to available big cores and can split helper threads. Device rules choose command threading, worker settings, GPU query or prebuild behavior and wait-sensitive Adreno KGSL clock control. Runtime thermal status/headroom can cap opt-in fast-forward and recover gradually. ADPF work-time hints and CPU/GPU splits, deadline-sensitive GPU boost and other tuning variants include development switches. These mechanisms and vendor game modes have uneven support. [CPU and hint setup][sched] · [Clock implementation][clock] · [Thermal policy][thermal] · [Android performance hints][hint] | **Investigate M3-07/M4-05**, after measuring scheduler/OS defaults under sustained conditions. Prefer supported OS scheduling/power hints and power-aware suppression of optional work. Prove correct lifecycle teardown and preserve the qualified 1× contract when signals are missing. **Reject** universal affinity, raw KGSL clock control and treating name-based mobile policy as a desktop default. |
| **Alternative renderers and drivers.** Joey64 bundles multiple native Vulkan implementations, uses hooks and private loading paths, and validates candidates against relevant CPU/OS support. Play builds disable user-driver import and GitHub updating. This carries executable-code trust, ABI, update and CVE tracking, signed-artifact, redistribution/source notices and channel obligations. Driver archive structure and provenance are distinct checks. [Driver catalog][drivers] · [Driver import][user-drivers] · [Channel build rules][build] | **Defer** any alternate backend or driver distribution outside baseline. Start with the selected OS driver and existing integration. Reopen only for a repeatable support-floor blocker with a matched A/B against the qualified path, independent visual/guest evidence, sustained performance, an explicit maintenance/security/rights owner and permitted distribution. GLideN64's HLE/renderer assumptions are incompatible with a drop-in fidelity-equivalent fallback. |

Reported examples illustrate why profiles must remain narrow. The Portal's
Standard-mode GPU boost improved reported Cruis'n USA 4× run rate from
50.4–57.1 to 58.8–59.6 fps. The Thor no-affinity control added about 5% work
per frame with no measured power saving in that test. App v0.2.14 describes
up to 22% improvement for Ocarina of Time on Adreno 610, with the underlying
core patches identified in the notes. These are workload and device observations.
Use both matched uncapped bottleneck tests and paced sustained runs, with
comparable scenes, cache state, device, temperature and clock/power conditions,
before adopting a policy. [Device notes][notes] · [Release][release]

## Pacing, latency and audio

| Joey64 behavior and evidence | Pinch64 coverage and disposition |
| --- | --- |
| **Choose pacing using the display.** App Auto treats a supported mode of at least 100 Hz at the current default display size as high refresh, using the available mode list so an idle 60 Hz state cannot change the default. Vulkan re-queries active refresh where timing is supported, uses regular refresh multiples or near-match timed slots, and changes strategy when queue delay or slow execution defeats pacing. Fractional timing for PAL on 120 Hz is dev-gated. The published test panels provide no VRR qualification. Surface recreation handles stale extents and display loss. [Android mode selection][refresh] · [Vulkan pacing][pacing] · [Surface audit fix][surface-fix] | **Strengthen M4-04/M4-05.** Read the active output and cadence from the bound surface. Qualify fixed equal, multiple and mismatched rates, PAL and irregular output, and re-anchor host clocks when mode/display changes. Keep a qualified simple fallback for missing feedback. **Defer** a VRR support claim to real supported-host results. Never copy the 100 Hz or near-match thresholds as universal. |
| **Avoid stale and redundant presentation.** It moves scanout relative to VI in the core, suppresses duplicate host presentations where appropriate, acquires later for irregular production and earlier when a stretch produces consecutive new frames. Timed delivery uses prior presentation feedback and bounded lead. Repeated presents can stabilize cadence at the cost of queue delay, and black-frame insertion needs explicit presentation even on duplicates. Dev fence-ahead, frame delay and present prewait proposals are experiments. [Core README][core-readme] · [Presentation and queue][pacing] · [Dev delay][frame-delay] | **Investigate M3-05/M4-04.** Prove the machine's scanout/readback exposure and output identity first. Compare unique output, repeat suppression, queue depth, missed cadence and input latency. Preserve interlaced history, audio and all guest work. Keep host scheduling independent of D22, with pacing-health signals shared. |
| **Device buffers and clocking.** AAudio requests low latency/exclusive and the native device format, with actual negotiated results varying by hardware. Host resampling steers occupancy and compensates small clock mismatch. The device buffer grows on xruns and the separate app target grows for underruns during eligible normal play. Wait smoothing and burst-aware margins address games that emit PCM in lumps. Quiet shrink is an opt-in development control. [Audio open and negotiation][audio-open] · [Queue and drift][audio-queue] · [Buffer adaptation][audio-grow] | **Strengthen M4-04/M4-05.** Reuse SDL on desktop and evaluate supported Android audio APIs. Distinguish hardware xruns, producer starvation, many short samples versus bursty guest PCM, and queue backpressure. Choose a scoped bounded buffer adaptation and test recovery to stable latency. Treat exclusive mode as a negotiable host capability with shared fallback and no requirement for frontend-owned libretro paths. |
| **Recover a broken output route.** Audio errors and callback starvation can trigger reopen outside the real-time callback. Repeated timeouts can drop to plain mode for the session, with backoff and a stop on repeated silent watchdog starts. Pause before close addressed a Duo failure on an MMAP stream with no timestamp. Resume can drop stale host samples toward target and crossfade. Timing statistics exclude warm-up, rewind, intentional speed transitions and refill intervals from ordinary comparisons. [Audio reopen][audio-open] · [AAudio teardown fix][audio-close] · [Normal-play statistics][sound-stats] | **Adopt within M4-04/M4-05.** Reopen outside the real-time callback, validate the new device/rate/burst and re-anchor without duplicate or lost guest execution. Bound retry, drop stale host output by an explicit policy, and expose unavailability. Test mute/fallback/recovery, route churn, pause and teardown races separately from 1× sustained pacing. Do not defer guest time to a failed device. |

The v0.2.8-era 120 Hz switch reports 0–9 ms added poll-to-display delay
depending on device, with substantial reductions in DK64 uneven
presentation in measured ten-minute trials. Near-60 timed pacing reduced
reported DK64 stutters from 685 to 81 over ten minutes on Retroid Pocket 5,
while adding delay on some lower-end panels and stepping aside when
execution fell behind. AAudio requested exclusive measured lower device
latency on Duo and Odin 3 but was refused on Flip. Presentation timestamps
and audio queue estimates cover specific segments of end-to-end latency. PAL
underrun growth was historically disabled by a fixed 58.5 fps qualification
check and now compares against the detected title rate. Use actual audio
block timing, independent clock markers and physical button-to-photon
captures for claims about the full journey. [120 Hz change][paced-change] ·
[Vulkan measurement notes][pacing] · [Audio evidence][notes] · [Rate-relative stats][sound-stats]

SDL3 already provides display/audio device events, timing and mappings for the
desktop integration. Evaluate Android's supported ADPF and audio paths and
measure the integration before choosing an extra platform dependency.
Android Frame Pacing's queue/fence approach and RetroArch's frontend-owned
timing are comparison points. Different compositor, audio server and
presentation-feedback support can change the best policy on the same device.
[SDL 3.4.22 display events][sdl-video] · [SDL 3.4.22 audio][sdl-audio] ·
[Android thermal and performance guidance][adpf] · [Android Frame Pacing][swappy] ·
[RetroArch comparison](PRODUCT_RESEARCH.md#presentation-and-access)

### Historical startup and output failures

- v0.2.9 reported repair of a restart loop after a manually selected driver
  would not load. v0.2.12 excluded shader compilation after reports of valid
  PowerVR startup being misclassified. v0.2.13 narrowed no-picture failures
  to a title first and extended slow-device handling. Current source still
  uses an output heuristic, so a valid dark scene remains a useful negative
  control. The public 1.5× resolution request was open when reviewed. That issue
  is evidence of demand, and fractional scale still needs renderer evidence.
  [v0.2.9][release-9] · [v0.2.12][release-12] · [v0.2.13][release-13] ·
  [Trial code][gpu-watch] · [Resolution request][joey-14]
- AAudio timeouts once left games at a few frames per second. Current code
  reopens on broader error causes, limits repeated silent opens and can fall
  back to plain audio. The v0.2.14 pause-before-close workaround is separately
  scoped to the reported Duo teardown path. Surface rollback and retry also
  need a resource-generation check to prevent retries publishing stale
  results. [v0.2.12][release-12] · [v0.2.13][release-13] ·
  [Teardown change][audio-close] · [Current audio path][audio-open]

## Game compatibility and content identity

Joey64's 248-entry `gamedb/games.json` is a research ledger dated December 7,
2026. Its schema records settings, open or parked issues, fixes, and
device-tagged observations. The app does not load it. Runtime policy lives in
the app's Kotlin and native host, the inherited Mupen ROM database, and core
code. The ledger is useful for choosing investigations, with its runtime claims
checked individually. Its documented selectors include three-character cartridge
families, header CRC pairs, normalized MD5, and disk catalog names. These
selectors give different levels of confidence and have different consumers.
[Ledger schema][joey-gamedb-schema] · [Ledger at app head][joey-gamedb] ·
[Runtime host rules][joey-host-rules]

The separate public compatibility export dated December 8 identifies its build
as **0.2.11**. Its 1,294 rows comprise 971 Runs, 307 Starts, 12 Broken, and
four Not a game. A sampled Runs record required an unattended start and a 3D
scene in the first 150 seconds. The export cites particular handhelds and has
curated entries as well as test results. Treat this as broad project-reported
triage. Pinch64's M5-02 owns exact-image, scenario, build, backend, default,
intervention, and evidence-level reporting. A comparable boot/attract check can
discover failures. An interactive mode, progress persistence, and restoration
need observations of those boundaries. Do not promote these counts to current
release qualification, hardware truth, or an exhaustive device-by-title matrix.
[Public compatibility export][joey-compat-export] ·
[Pinch64 evidence levels](TESTING.md#compatibility-evidence-levels)

| Joey64 behavior and evidence | Pinch64 coverage and disposition |
| --- | --- |
| The Mupen core normalizes three byte orders and computes MD5 over the normalized image. Its INI falls back from full MD5 to CRC1/CRC2, and its unknown-image path recognizes the Advanced Homebrew header or infers save type from a base ID, with a 4-Kibit EEPROM fallback. Host sync and RSP lists can apply to every region, revision and derivative sharing the truncated ID. Onegai Monsters has an exact-MD5 renderer rule. [ROM recognition][joey-core-rom] · [Host lists][joey-host-rules] · [Renderer rule][joey-game-renderer] | **Strengthen** the M4-01/#34 identity consumer contract under the automatic hardware assignment. Pinch64 already implements full normalized SHA-256 for recognized raw cartridges. Require exact normalized identity for consequential compatibility exceptions. A declared, validated homebrew format may carry hardware requirements through that resolver. Unknown images keep their generic path. Keep heuristic family matches in display, search or research. M5-02/#39 records the scope and result, while the machine and adapters retain their existing owners. |
| Compatibility switches include conservative synchronization through fast-forward (Pokémon Snap, Resident Evil 2, Blast Corps, Tony Hawk 2 and others), cxd4 in place of paraLLEl-RSP for three Boss titles, and explicit timing fields in the core's INI. Snap's photo judgment consumes framebuffer/depth data. Hey You, Pikachu! received an AI DMA timing override and both a host sync rule and a more general late-DMA guard. [Host lists][joey-host-rules] · [0.2.14 release][joey-core-release] | **Strengthen** M2-01–06, M3-01 and M3-05 with independent traces of the actual interaction, for example CPU-to-RDP feedback, arbitrary microcode, or device timing. **Investigate** timing substitutions as failure leads. Derive a shared fix first. Any qualified fallback must preserve the same guest observations. A temporary divergence needs a documented guest effect, exact applicability, evidence, a regression and a retirement condition. |
| Compatibility investigations found a translated Sin and Punishment hook running from cartridge ROM, Futureshock 64-bit register liveness and delay-slot issues, and recompiler interrupt writeback losing dirty registers in NFL Quarterback Club 99. Joey64 removed the Sin and Punishment interpreter exception after adding cartridge fetch, and the other fixes reached the relevant releases. [Cartridge execution fix][joey-cart-jit] · [Futureshock fix][joey-futureshock] · [NFL writeback fix][joey-qb] | **Adopt** these as focused regression leads under M2-01/#26 and M3-02/#2 and M3-03/#5 where uncovered. Use redistributable snippets for cartridge execution, branch fall-through with a live high half, ERET and interrupt hand-off. Compare against independent expected observations before relying on a Joey64 or shared Mupen result. |
| Some compatibility paths deliberately change the guest. Joey64 follows an M64Plus FZ precedent for odd PI cartridge DMA on unknown images and some hacks, and a Project64 precedent for suppressing an out-of-RDRAM DMA for Featherlight. Its code comments distinguish those behaviors from hardware. It computes boot checksums for changed Virtual Console dumps and uses short-image zero-fill in cases described by its core README. Homebrew using libdragon motivated VI activity independent of guest VI interrupt enables. [PI exception][joey-pi-drop] · [ROM rules][joey-core-rom] · [Core README][joey-core-overview] | **Reject** using database membership to change default PI behavior and **investigate** affected PI/boot/VI boundaries in M2-02/#27 and M2-04/#29. Separate actual hardware behavior, malformed or nonretail content, and emulator-dependent software. Compare bus decoding, register effects, time and interrupts as well as boot. An explicit compatibility mode would require its own identity and evidence. |
| Runtime content edits include the Thornmarked host patch (code, CRCs, length and expected bytes), SM64-family display-list and level-script rewrites, and a post-0.2.14 negative far-plane scan. App main removes Last Impact’s GLideN64 override on the premise that this core fix applies. The app’s recorded core lacks it, so these two source changes establish a candidate pairing and leave its behavior with the recorded bundle unverified. The core's SM64 rewrites run after its MD5 calculation, preserving the original hash while changing effective ROM bytes. A previous broad combiner scan affected Body Harvest, then was narrowed. The app's 64DD beta fix checks a whole-image MD5 and expected bytes, patches the working disk, and can patch a matching existing whole-disk save in place. In core history a proposed Japan retail IPL fallback for a development disk was reverted after a device run stalled. [Thornmarked patch][joey-host-patch] · [Core rewrites][joey-core-rom] · [Last Impact app change][joey-last-impact] · [Core far-plane change][joey-far-fix] · [Disk fix][joey-disk-fix] · [IPL revert][joey-ipl-revert] | **Reject** silent guest patching, unchanged identity for changed content, and in-place conversion of a player's disk save. **Adopt** the useful investigation: Thornmarked exposes cache visibility, while a malformed combine, a retained VI blackout, and negative projection depth exercise the true pipeline. M2/M3 own hardware behavior. M6-19/#419 may offer a verified opt-in recipe with a distinct effective identity and explicit progress ownership. M6-14/#405 and M6-15/#406 own 64DD IPL/controller and media qualification. |

For a proposed exception, retain the base and effective identities, class
and semantic effect, trigger and instruction/byte boundaries where relevant,
provenance and rights, affected path and build, a counterexample outside the
scope, regression observation, and removal or reconsideration condition. Record
original hardware expectations separately from an emulator's successful
workaround. A matching launcher title, legacy CRC, report with unknown revision,
or green attract-mode screenshot can nominate a case for M5-01/#38 and M5-02/#39.
The M5 inventory is evidence, while the reviewed exact rule belongs to the
owning resolver or subsystem. Read shared-lineage comparators as cross-checks
and use separately derived hardware documentation or authored diagnostics for
consequential guest expectations.
[Pinch64 configuration and exceptions](IMPLEMENTATION_PLAN.md#58-configuration-and-exceptions)

## Internal execution and rendering optimization

The fork starts from Mupen64Plus-Next, which embeds Mupen64Plus, GLideN64,
cxd4 and paraLLEl-RSP. Pinch64 pins the standalone export at
`388d70f5835b352d841d9d9e5a08c5de01470f41`. Its source marker and the
vendored marker in Joey64's RDP update both identify the upstream
paraLLEl-RDP source `1cecd042b2619bc505c12bfdc713808386f2b54d`.
Joey64 has its own import history and later changes. Joey64's upstream tracker
also follows paraLLEl-N64 and records individual transfers and non-applicable
changes. The maintained alternatives have different machine and timing
contracts. Treat the Joey64 core as a source of experiments and regressions.
Prefer a qualifying change in the already selected dependency or the smallest
adaptation at Pinch64's explicit boundary. Do not infer redistribution rights
from the outer core license. Track the actual files and generated banks, MIT
paraLLEl-RDP/Granite, GNU lightning's LGPL terms, and the GPL-3.0-or-later foir
shadow renderer independently. Joey64 also removed its old non-commercial
Angrylion variant. [Fork and notices][joey-core-overview] ·
[RDP update][joey-rdp-import] · [Joey64 source marker][joey-rdp-source-marker] ·
[Standalone export source marker][standalone-rdp-source-marker] · [Upstream tracker][joey-upstream-tracking] ·
[foir provenance][joey-foir] ·
[Pinch64 dependency boundary](DEPENDENCIES.md#parallel-rdp-integration)

| Observed method and limitation | Disposition in existing work |
| --- | --- |
| **Equivalent scanout/present suppression.** The core compares VI configuration, hashes the relevant RDRAM rows, tracks draws to those rows, and keeps interlaced scanout. The host can keep displaying the prior image without acquiring or presenting another swapchain image. A release regression exposed two refreshes per host iteration where the second duplicate hid the first new image. Joey64 reported +21.5% uncapped on an Odin 2 Portal for repeat skipping. Its separate optional draw-dropping feature can leave a stale framebuffer. Resident Evil 2 visibly failed when reading such a buffer. [Scanout decisions][joey-repeat-logic] · [Default and bench][joey-repeat-history] · [Frame-skip exception][joey-host-rules] | **Adopt** equivalent suppression within M3-05/#9, M3-07/#10 and M4-04/#11. Count guest progress, VI fields, game draws and host presents independently. Verify same-address rewrites, new/duplicate sequences, interlace, native filtering/history and output recreation. Preserve any guest and recording consumers' observations. **Reject** dropping required guest RDP commands as automatic quality recovery. |
| **Dependency-aware sync.** Out-of-order GPU completion is contained through CPU fault tracking, a never-protected alias, range masks, GPU timeline values, deferred uploads and TMEM overlap checks. Earlier windows that left a page open, split waits that unlocked writes too early, missing depth/color copy-back spans, and direct out-of-order uploads caused stale reads or wrote over later CPU/DMA data. The published 0.2.14 whole-page async DMA guard covers PI, SI and SP including the RSP's own DMA after a release audit. Source head narrows it with 64-byte masks, and its project reports a 23/23 short set on Pocket Block and Duo Lite. The separately maintained paraLLEl-N64 diagnosed a comparable pending-image hazard in Killer Instinct Gold. [Precise access repair][joey-sync-window] · [Split repair][joey-sync-split] · [RSP DMA audit fix][joey-dma-audit] · [Narrow guard][joey-narrow-guard] · [Parallel fork cross-check][parallel-n64-dma] | **Strengthen** M2-04/#29 and M3-05/#9. Retain ordered source versions and completion in instance-owned machine/renderer APIs, with conservatively known ranges. Include imported and mirrored RDRAM, CPU/RSP/PI/SI accesses, partial overlap and disjoint bytes, TMEM uploads, depth/hidden memory, interrupt timing, and outstanding old-generation work on restore. Establish the conservative path before narrowing stalls. **Reject** fault-handler, global-environment and shared-alias policy as the mechanism for Pinch64's canonical memory. |
| **Selective transfers, fast fills, and GPU overlap.** Joey64 ported differential page uploads from paraLLEl-N64, tracks written spans, reports CPU/GPU wait time, and uses guarded bulk full-row fills and a bounded partial-rectangle kernel. Its host picks a lock-free command ring with lazy/adaptive wake or single-thread command processing by device/driver. App head adds the latter on Adreno 610/613 with Turnip. Skipping entire depth clears was a diagnostic that intentionally drew incorrectly. Its no-8/16-bit shader fallbacks use wider views and device-qualified variants. It also tested 1× CPU shadow rendering for readback on a narrow Conker/Adreno path, outside netplay. Joey64 reports 39.4 to 53.7 emulation fps on RG 55G1, with no benefit on tested faster GPUs and no general equivalence demonstration. [Differential upload][joey-differential-upload] · [Fill path][joey-fills] · [8/16-bit alternatives][joey-core-release] · [Adreno command scheduling][joey-gpu-commands] · [CPU shadow gate][joey-host-rules] | **Investigate** selective traffic, guarded color/depth clear and worker overlap under M3-04/#8 and M3-07/#10 after fixtures establish hidden coverage, read/write masks, TMEM feedback, exact rectangle edges, and source versions. Attribute actual cost and compare app-equivalent workloads. **Defer** mobile shader fallback until M4-05/#12 has a supported device case. **Reject** the shadow renderer as a beta dependency and **defer** re-evaluation to measured severe readback tails with independent guest-state equivalence. |
| **Native and enhanced feedback.** Joey64's host sets the upstream supersampled readback option: at increased scale, it can downsample the enhanced render for guest-visible data instead of doing a second native pass. Its reports show uncapped gains on several handhelds and a limited Snap photo check. The reports themselves note feedback artifacts in another emulator's evaluation. Native-first submission, upscaling at runtime and reduced-quality speculative hidden renders are separate techniques. [Joey64 test notes][joey-perf-notes] · [Native-first and enhanced path][joey-enhanced-renderer] | **Reject** substituting the host-enhanced result for native guest-visible state without equivalence. **Investigate** E16 and M3-05/#9 for qualified native/hidden/TMEM and feedback/history preservation, finite transition costs and restore/replay agreement. Keep controls startup-only when live transitions fail that contract. M4-07 retains speculative effects isolation and separate qualification. |
| **RSP and CPU preparation.** The optional core switch enabled by the app ports beebono's ARM64 vector lowering, packed native allocation, faster dispatch, and guarded SP DMA/IMEM invalidation. Joey64 also uses CPU jump caching, optional compile-from-snapshot on a worker with interpreter fallback, per-game lists and local replay of observed RDRAM blocks only once their code matches, with queue and cache caps after churn. Its RP5 Banjo RSP-only trial lost throughput when faster RSP batches woke the RDP worker more often. Its HLE audio routing and microcode/backend substitutions are separate from vector lowering. [ARM64 port][joey-rsp-port] · [Upstream branch revision][joey-beebono] · [CPU block preparation][joey-drc-list] · [Joey64 device results][joey-perf-notes] | **Strengthen** M3-01/#32, M3-02/#2 and M3-03/#5 with cost attribution, before-effect exits, SP DMA timing, vector and accumulator/flag expectations, and invalidation on IMEM/cache/code changes. **Investigate** optional local code preparation in M3-08/#6 and M3-09/#7 only after native lifetime and visibility qualify. Retain the existing paraLLEl-RSP comparator and reference path. **Reject** substituting HLE tasks or timing heuristics for the shared guest contract. |
| **Resource reuse and preparation.** A pipeline cache is per driver, saved off the emulation thread with backoff when dirty. Joey64 distinguishes driver cache data, recorded shader requests and compile scheduling, including ubershader fallback and bounded waiting for urgent preparation. An experiment waiting fully for known variants took 7–9 seconds to show output and is off by default. It tested smaller Granite allocation blocks and retaining reusable large buffers. Several handhelds reported 230–290 MB lower memory, with a resource-reuse penalty when disabled. Current core has a further Mali fence wait change for a reported DK64 failure. [Cache writer and bench][joey-pipe-save] · [Dirty-cache pacing][joey-pipe-backoff] · [Known-first negative trial][joey-known-first] · [Allocation trial][joey-memory] · [Post-release Mali wait][joey-mali-wait] | **Investigate** M3-04/#8 and M3-07/#10 scopes with cold, warm, corrupt and foreign caches, resource pressure, pipeline latency and cancellable background work. Cache identity must include the actual driver/backend/ABI and eligible source, with disposable storage and safe recreation. Prefer bounded reuse and actual device completion evidence. Do not turn mobile allocator knobs or latest driver-specific code into a PC release requirement. |

### Reproducibility and focused qualification

Probe new correctness paths before adopting their performance knobs. The
0.2.14 release ported open upstream proposals for RSP DMA address alignment
and RDP chroma-key support. Use independently derived hardware expectations
at M2-03/M2-05 observation boundaries when evaluating those results. A prior
primitive-cap optimization binned past its runtime limit and lost tiles until
Joey64 repaired the flush bound. These cases argue for command limits that
match allocated resources and testing the actual shader variants.
[RSP alignment proposal][parallel-rsp-dma] · [Chroma-key proposal][parallel-rdp-key] ·
[Primitive limit repair][joey-primitive-limit]

The project documents A/B uncapped fixed-state runs (speed cap disabled,
audio dropped, presentation settings controlled), frame-time logging, input
probes, and RDRAM hashes. It also publishes device findings in the game ledger,
release commits and compatibility export. An uncapped fast path measures
headroom under those controls. It cannot establish stable paced play, audio
continuity or input latency. Settle GPU writes before comparing state hashes,
and evaluate a separate paced run at the same guest settings. Compare native
RDRAM, hidden RAM, TMEM, interrupt/order and continuation at named boundaries,
as well as VI output and measured present timing. Include fixture provenance,
exact app/core/driver, optimized path actually used, cache state and a workload
chosen before looking at the result. M5-03/#40 and M5-04/#15 own comparator
and sustained release claims. [Joey64 experiment notes][joey-perf-notes] ·
[Pinch64 optimization and equivalence policy](IMPLEMENTATION_PLAN.md#10-verification-and-performance-policy)

Independently ran `bash mupen64plus-rsp-paraLLEl/tests/dma_diff.sh` on
Linux x86-64 with GCC 14.2.0 from the alignment change
`15663f4227d326a0e17729f0121dfe9e136f60ce`. It reported 20,000
iterations, zero mismatches against its saved implementation. The same script
on the shipped core and audited head fails at link time. Its isolated harness
lacks `rdram_dma_guard`. Head also requires
`rdram_dma_guard_src`. That reproduces a test-integration gap, with no claim
about the emulator binary or ARM64 DMA correctness. The inherited GitLab build
configuration, RSP differential tests, Android/Kotlin unit tests and project
bench tools are useful sources of method. A green app, script or suite would
still need the backend and hardware scope its results actually cover.
[Alignment change][joey-rsp-alignment] · [Current test harness][joey-dma-harness] ·
[Current guarded access][joey-dma-access] · [Inherited build matrix][joey-core-build]

## Protect progress and recover sessions

| Joey64 behavior at the inspected app revision | Pinch64 coverage and disposition |
| --- | --- |
| **Ordinary progress.** The libretro host checks for changed combined save memory every 120 host-loop frames, on pause, and on exit. It writes a sibling temporary file, checks flush and file sync, then renames and records the committed bytes. Failed writes are retried. It reads an existing save by name, with a legacy content-hash fallback, and logs the byte count even on a short read. There is also a best-effort Java/native crash-time save hook. The maintainer reports Odin 2 Portal crash tests for that hook. [Host persistence][j-save] · [Write clock][j-save-clock] · [Crash hook][j-signal] · [Device report][j-signal-history] | **Strengthen M4-03 (#36).** Standalone raw-media and libretro save-memory diagnostics already exist, and D26 requires one writer per medium. Ordinary saves must commit safely as play progresses, independent of snapshots. Measure write cost and loss window. Qualify replacement, reopen and supported power-loss/process-exit semantics separately. **Reject** making a fatal signal or crash callback responsible for durable progress. Libretro continues to follow the frontend’s owner and memory contract. |
| **Recovery checkpoint and Continue.** A state worker captures on a two-minute timer by default during active play (Off/1/2/5), captures on eligible Android backgrounding, and offers per-game recovery separately from the quit slot. Default Continue asks. Always can use the quit slot or, on post-release main, the latest manual slot. Never opens fresh. The post-release commit reports slot, auto and fresh checks on a Retroid Pocket Duo. Hardcore/room and failed-start conditions affect eligibility. The reported Odin 2 Portal MK64 Home → process kill test observes a retained file on that build. [Defaults][j-save-options] · [Start][j-recover-timer] · [Timer][j-recover-tick] · [Background][j-background] · [Checkpoint files][j-recover-file] · [Background device evidence][j-background-history] · [Post-release Continue check][j-continue-history] | **Adopt within M4-03/#36 and M4-09/#370 after restore qualification. Strengthen Android M4-05/#12.** Use the existing checkpoint boundary for coalesced, single-flight capture from a live owned session, bounded immutable staging and worker compression/I/O. Stale generations and speculative or incompatible sessions cannot publish. Offer last validated compatible recovery with its age or ordinary saved progress. Retention applies to validated checkpoints only. A failed capture or restore leaves them intact. Set interval, quotas and UI from measured recovery age, pause/stall and I/O cost. |
| **Quit-state history and undo.** Manual slots have thumbnails. Configurable quit-state rotation stages a raw checkpoint locally, schedules further writing after exit, replays pending writes at next startup, and can keep the prior recovery while a quit state commits. Undo Load captures the state before the last manual load. Undo Save keeps the old slot, picture and time. Both are in memory for the session. The Thor SD-card timing in source reports about 0.15 s capture and about 8 s write for the cited case. Recovery data, timestamp and thumbnail are individually published files in the inspected implementation. [Staging][j-stage] · [Quit path][j-quit] · [Undo and load][j-undo] · [Undo capture][j-undo-load] · [Recovery publication][j-recover-file] | **Adopt staged intent and defer richer history/undo to qualified snapshot UI.** M4-03 owns a recoverable commit for each generation, including required metadata, ordinary-media lineage and checkpoint/state compatibility. M4-09 presents distinct game save, recovery and user snapshot actions. An optional thumbnail cannot invalidate recoverability. A rejected load, a dropped process during rotation or a change in media authority must preserve the last usable generation. Show consequences before restored media can become a new ordinary save commit. |
| **Backup, free space and portable storage.** Default On start backups (daily/off also available) deduplicate unchanged saves, prune after creating the new copy, and compress disk saves. Manual delete/restore asks the save manager to back up first. Joey64 supports selected Android Storage Access Framework folders, a local native working copy for saves, backup ZIPs, and settings restoration. Free-space estimates can be unavailable. Data-folder move runs outside the view’s lifecycle, checks target access, and retains the old grant for remaining conflicts or failures. Sync can retain an external conflict as a separate copy. [Backup policy][j-backups] · [Delete/restore][j-restore] · [Free space][j-space] · [Folder move][j-move] · [Working-copy sync][j-sync] · [Backup manifest][j-zip] | **Strengthen M4-03/#36, M4-05/#12 and release M5-05/#41.** Require validated backup before destructive changes, upgraded-format publication, or replacement restore. Distinguish confirmed absent, unavailable, changed and committed media. A capacity estimate informs the UI. Actual writes must handle exhaustion and failures at every stage. Validate the staged new copy, publish through the destination owner, verify reopen, then retire only eligible managed versions. Keep both conflict copies and preserve original input and old roots. A provider lacking safe-write capability uses local storage and explicit export or a clear error. **Defer** automated cross-device reconciliation and multi-generation checkpoint history beyond measured need. |

### Historical defects and source findings

| Finding and evidence level | Acceptance consequence |
| --- | --- |
| **Early recovery deletion on switch.** Audit 4 A-M1 found that an unreadable next game could delete the outgoing game’s recovery. The repair moved explicit clearing after ROM resolution. Current source still stops and finishes the old session before resolving the new one and clears after extraction, ahead of core/renderer initialization. A separate onDestroy branch can clear a finishing activity’s recovery when its keep flag is unset. The latter is a source-derived lifecycle risk without an independent device reproduction. [Audit finding][j-audit-a] · [Repair][j-switch-history] · [Current switch][j-switch] · [Teardown][j-teardown] | M4-03/M4-09 stage resolve, readiness, old-owner commit and activation as a transaction. Keep old session or validated recovery until the replacement is usable. Cover active-session external Open, no-content invocation, a successful read followed by initialization failure, and stale teardown events. |
| **Picked folder temporarily unreadable.** Audit 4 B-H1 found a blank working save could replace an unread external save. The fix and follow-up retain a differing recognized external save and advance one separate pending backup per start. The current implementation can still start without the selected save and uses provider size/time stamps plus a size-bounded digest for known copies. Providers lacking a usable listing/timestamp can leave ambiguity. These limits follow from source inspection. [Audit finding][j-audit-b] · [Fixes][j-backup-history] · [Current sync][j-sync] · [Conflict test source][j-sync-test] | M4-03/M4-05 fault-inject revoked permission, lost or incomplete provider listings, changed or absent timestamps and two independent writers. One local writer provides local scope. Binary conflict versions need explicit resolution, including display of held copies and their origins. |
| **Storage and retention failures.** Audit 4 A-M2’s full-disk logging restart loop was repaired by guarding per-exit writes and still advancing its watermark. Audit 3 distinguished unchanged backup from backup failure before destructive restore/delete. Audit 4 B-L1’s large disk-backup restore concern still has a source basis. The reader loads an entire file then an expanded member into memory. The release notes record a separate low-memory failure from save-slot pictures and its mitigation. The source also uses multiple renames for a state, and recovery state and metadata can be from separate publications. [Audit report][j-audit] · [Current exit logging][j-exit-log] · [Restore and backup gate][j-restore] · [State writes][j-recover-file] · [Thumbnail mitigation][j-thumb-history] | Exercise baseline boot with no diagnostic storage, ENOSPC during payload and metadata writes, an interrupted migration or upgrade, concurrent readers and failed backup/deletion. Stream large restores under declared limits, keep useful committed copies and report space/provider failure independently of game progress. |
| **Ambiguous media owner.** Joey64 follows ROM/archive basenames for save and settings paths, an intentional interoperability convention. The same stem from different folders or revisions can collide. Audit 4 D-M2 found loss on switching Game Boy save selections. The current path retains played copies per selection and compares timestamps before restoring one. The audit’s netplay joiner overwrite was repaired with write suppression and an Odin 2 Portal/Odin 3 Portal MK64 developer check. The host still participates with its ordinary save. [External launch semantics][j-launch] · [Per-selection Game Boy copy][j-gb-save] · [Netplay fix and scoped check][j-audit-fixes] · [Current write guard][j-save] | Preserve exact content/medium association and per-player card identity via D26, with M6-07 (#398) handling Game Boy media after the applicable protocol work. Keep both previously valid versions through a switch and refuse ambiguous writable association. Preserve D24’s isolated room media and explicitly qualified confirmed-progress export in the existing multiplayer packages. |

## Make controls usable on first play

Joey64 recognizes Android gamepad/joystick sources, detects the built-in pad,
uses VID/PID, keys, axes and constrained name rules for known N64-shaped pads,
and otherwise maps by physical positions. Its static table draws on
RetroArch automappings, SDL_GameControllerDB and Android observations.
Ambiguous hardware can be disambiguated with a button press in the Controls
page. AYN and Retroid device profiles preserve physical positions across
Xbox/Nintendo or Retro firmware layouts. Joey64 distinguishes passed-through
devices using name/ID combinations and migrates certain old mappings that
match its old defaults. AYN’s indistinguishable passthrough case remains
documented in the source. A user’s Xbox-label request and a Retroid RP5/G2/Nova
layout-toggle regression support collecting both mapping and label evidence.
[Mapping implementation and provenance][j-map] · [Detection/migration][j-pad] ·
[Controller-label report][j-label-issue] · [Toggle fix][j-toggle-history]

Four player bindings use Android descriptors and runtime IDs, per-player
mapping and feel, and global/per-game choices. Joey64 offers connection cards,
remembers seen devices, can claim a free seat, and can pause on disconnect with
reconnect, built-in/touch or continue-without choices. A prompt can move the
built-in assignment or swap setups. New-controller modal handling differs in a
room. Touch overlays can hide on physical-controller use and reappear on touch,
and have an editable layout. Stickless built-in layouts use the D-pad for the
stick and a hold layer for C-buttons. The no-L3/R3 fallback was chosen because a
particular handheld advertised inert analog axes. TV uses remote-accessible
navigation/safe area and starts with no assigned built-in pad. The TV/TalkBack
reports and unit cases establish scoped UX work. General-purpose docking,
indistinguishable-controller recovery and actual assistive technology coverage
remain open questions. [Assignment][j-pad-assignment] ·
[Disconnect and reconnect][j-pad-reconnect] · [Prompt behavior tests][j-pad-tests] ·
[Touch switching][j-touch] · [Stickless and TV defaults][j-pad] · [TV audit][j-tv]

Joey64’s analog-only trigger fallback synthesizes trigger button behavior for
the tested class of controller. Its local stick calibration learns per
descriptor and direction, starting from profile ranges, and persists larger
observed reaches. A round default deadzone and linear transfer are adjustable
alongside range, optional octagon gate, curve, anti-deadzone, invert/swap and
trigger threshold. Per-game profiles, one-to-many bindings, latch/turbo and
macros widen access and can alter effective guest input. The stick unit cases
check the chosen curve and geometry. Original-controller measurements govern
Pinch64’s physical targets. [Trigger fallback][j-triggers] ·
[Learned range][j-calibration] · [Response][j-feel] · [Controller inheritance][j-control-store]

**Strengthen M4-02 (#35)** using the existing SDL3 desktop gamepad facilities,
Android input APIs and frontend-owned libretro mappings. Use a qualified
position default plus visible controller-specific legends and explicit
press-to-confirm when claims are ambiguous. Retain separate runtime instance,
durable preference and player/port/card identities. Keep automatic reassignment
to an unambiguous reserved or free seat and require an explicit move for
occupied seats. Release stuck inputs on disappearance, retain each player’s
progress owner and submit resulting values at guest observation boundaries.
Qualify one-, two- and four-player reconnect, two identical models, keyboard
mixes, missing-at-start and title-specific dual-controller use. Exercise center,
cardinal, diagonal and recenter with original-stick evidence. Treat
calibration as local, reversible and stable within a qualified session. Record
effective guest input for replay. **Investigate** Android-specific aliases,
dock/undock, remotes, analog-to-trigger, stickless and touch handover in M4-05
(#12), using actual device/OS evidence. M4-09 (#370) owns usable focus and
recovery actions, and M6-23 (#423) owns extended assistive workflows. Treat turbo
and macros as explicit input modifications with replay and integrity rules.
[Selected SDL gamepad API][sdl-gamepad] · [Pinch64 input plan](IMPLEMENTATION_PLAN.md#input-and-peripherals)

## Help players switch from another emulator

| Joey64 behavior | Pinch64 coverage and disposition |
| --- | --- |
| **Guided first run.** Select a ROM folder and save location, then optionally import RetroArch/M64Plus FZ data. Both flows can be revisited from Saves. Android’s document-tree picker scopes access. The import wrappers read the source and preview new, duplicate or conflicting files. A user-reported Xiaomi 17 orientation/configuration change restarted the picker journey. The published fix preserves the launcher across those changes. [First-run routing][j-onboard] · [RetroArch picker][j-import-ui] · [Orientation fix and report][j-orientation] | **Adopt the optional, resumable journey under M4-09 and M6-18 (#418).** Make direct Open playable on a clean profile. Request read permission to user-authorized source roots only. Preserve originals and preview proposed items, format, scope, association, destination, conflicts and skips before a write. Rescan changed candidates before commit. Exercise canceled, retried and interrupted plans and preserve recoverable destination originals after a partial failure. |
| **RetroArch.** Supports flat/per-core/per-content folder layouts within bounded depth, including scan of a user-selected subtree. The Joey64 importer treats a .srm of 296,960 bytes as a candidate and recognizes Mupen-family state wrappers. It copies by basename, picks the newest same-name source and leaves others out, checks identical destination bytes, and uses checked writes for approved replacements. Shader presets and bezels have separate user-chosen import paths. [RetroArch importer][j-ra-import] · [Conflict and write paths][j-ra-plan] · [Shader path fix][j-shader-history] · [Content and options documentation][j-readme] | **Strengthen M6-18/#418** with a declared RetroArch release/core/container profile and offsets, board size and byte order. Where same-name candidates remain ambiguous, show all and ask. Use M4-06/#13 to qualify the real frontend’s own directory and save-memory behavior first. Stage shader and bezel import with M6-20/#420. **Reject** using one length, extension or a newest-file rule to authorize association or writer ownership. |
| **M64Plus FZ.** Recognizes per-game GameData directories and flat files. Grouped content uses an MD5 embedded in the directory. Flat candidates use Mupen state header evidence or weaker name evidence. It maps EEPROM, SRAM, FlashRAM and four Paks into the Mupen64Plus-Next combined save layout, merges supplied regions and bounds decompressed state reads. It can choose a suggested conflict action from time played and preserves candidates as read-only input. The optional real-data test depends on a supplied local FZ export, while synthetic fixtures cover scanning and conversion. [FZ conflict default][j-fz-clash] · [FZ discovery][j-fz-find] · [Flat evidence][j-fz-flat] · [Conversion][j-fz-convert] · [Fixture harness][j-fz-real] | **Investigate and qualify M6-18 profiles after the first interchangeable ordinary-save path.** Keep standalone blank/multi-game Paks independent of ROM assignment. Verify split/combined or word-swapped layouts on exact source versions and by cold in-game progress reload, and round-trip where supported. Offer unmatched or oversized data as unresolved. Preserve every unimported file. The bridge between related Mupen descendants supplies parser ideas. **Reject** promising Pinch64 continuation from a recognized foreign snapshot wrapper. |

Mupen64Plus’s per-medium files and configured names, RMG’s frontend paths,
Project64’s word-swapped SRAM and separate Paks, and Gopher64’s distinct
digest-based names are already audited. Reuse that evidence for a small set of
qualified ordinary-save profiles and read-only discovery. **Defer**
controller preference, ROM-directory/metadata, texture and shader import until
a known field mapping and reversible pilot earn maintenance. Move user-selected
readable locations through the existing M6-19 library owner and guest-neutral
presentation preferences through M6-20. M4-09/M5-03 can measure setup decisions,
migration previews that need intervention, successful cold reload, and the
player’s ability to locate and recover both versions. [Existing migration research](PRODUCT_RESEARCH.md#migration-and-content)

## Presentation and display behavior

| Joey64 mechanism and evidence | Pinch64 coverage and disposition |
| --- | --- |
| Aspect Auto uses 4:3 unless a selected code or known native mode supplies 16:9 or 21:9. Integer scaling, stretch and a shared Vulkan/GLES display rectangle are implemented. The native widescreen lookup uses a three-character code under global widescreen opt-in. The player still has to set the in-game option. Joey64 assumes the aspect without observing whether that option was set. [Aspect resolver](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/VideoSettings.kt#L360-L366) · [Native mode list](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/GameExtras.kt#L136-L177) · [Output rectangle](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/display_opts.h) | **Strengthen** native geometry and output recovery in M3-05, M4-04 [#11][issue11] and M4-09 [#370][issue370]. **Investigate** verified anamorphic-mode guidance in M6-20 [#420][issue420]. A support list can offer instructions while the qualified native geometry remains effective until the active mode is known. |
| Joey64 separates trimming blank VI area and cropping edges the game draws. Crop can be uniform or edge-specific. Automatic crop uses digest overrides and regional or family header codes, including exceptions for borderless builds and homebrew using a retail code. Evidence includes two attract-mode screenshots per game in one pass and in-game samples in others. Its Beetle Adventure Racing recommendation preserves racing action but crops the menu film strip. After v0.2.14 the default trim locked to a table of 790 game codes or the first nonzero detected border, because changing VI bounds visibly zoomed Pokémon Stadium 2. Joey64 reports Odin 3 Portal checks on that game and Super Mario 64. [Crop policy](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/GameCrop.kt#L15-L38) · [Crop rules](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/GameCrop.kt#L249-L286) · [Post-release trim change](https://github.com/JoeysRetroHandhelds/Joey64/commit/b527e43141f1ee5d0cddc080573b503213b76d30) | **Investigate** within #420. Use decoded VI fields and hardware observations for the field and active aperture. Treat a game-drawn matte or TV overscan preference as host presentation. Require menus, HUD, transitions, aspect, PAL/NTSC and applicable revisions for a metadata pilot. **Reject** table-wide crop or first-picture inference as a fidelity default. |
| Look Auto selects original VI filters at native size and a sharper look at enhanced resolution. Shader Auto selects sharp pixels at 1× when the screen height has no integral multiple of 240. Weave/Bob, supersampling, sharpening, color adjustment, color-vision filters and 120 Hz black-frame insertion are available. The weave default follows reports of bob shimmer in upscaled still 480i scenes. Presets, previews, live controls and RetroArch Slang and overlay imports are implemented. Overlay matching uses name variants, orientation and the alpha aperture. RetroArch preset import needed a fix for paths outside the preset's folder. [Filter/deinterlace](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/VideoSettings.kt#L261-L341) · [Shader Auto](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/Picture.kt#L111-L154) · [Overlay matching](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/RaOverlay.kt#L44-L153) · [Preset import repair](https://github.com/JoeysRetroHandhelds/Joey64/commit/595829ea0b1322262c2b2e149aa5be9a0f9e91ad) | **Strengthen** existing VI qualification and native capture. **Investigate** one M6-20 host filter or preset with qualified deinterlacing, safe display changes and quick return to native. M4-06 [#13][issue13] preserves frontend-owned shaders and geometry. Consider reuse only when licensing, FFI and shader costs warrant it. **Defer** automatic bezels, shader stacks, black-frame insertion and display simulation. |
| Android layouts respond to dimensions, orientation, cutouts and TV mode. Orientation can govern game, library or both, with a game override. Joey64 reports compact layout use on a secondary display and implements TV-safe and remote navigation. General automatic secondary-screen selection was unverified. Issue #15 documents first-run setup resetting when rotated on a Xiaomi 17. The repair retains activity state across covered configuration changes. [Layout](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/layout/ScreenLayout.kt) · [Orientation](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/ScreenTurn.kt#L5-L33) · [TV capabilities](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/layout/Tv.kt) · [Rotation repair](https://github.com/JoeysRetroHandhelds/Joey64/commit/d2386e757602c3c3808d08ca90b2da08bd51de33) | **Strengthen** M4-09 and later Android M4-05 [#12][issue12] with coherent same-session output after screen-size/fullscreen/display change, then first-run continuity through rotation and cutouts on the claimed host. **Defer** secondary-display UI and unqualified TV/handheld modes. M6-23 [#423][issue423] owns deeper assistive-technology and localization qualification. |

The older audit's exact-crop popup crash and a panel showing Off while a game
used its default received separate fixes. The first had an Exact 10 check on
a Thor and the second an Ocarina of Time check on an Odin 2 Portal. Test one
effective value across Pinch64's preview, quick controls and ordinary settings.
Derive output expectations from VI/parity/history, previous frame and measured
bounds. [Audit fixes](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md) ·
[paraLLEl-RDP VI](https://github.com/Themaister/parallel-rdp/blob/1cecd042b2619bc505c12bfdc713808386f2b54d/parallel-rdp/video_interface.cpp#L917) ·
[Independent ares scanout](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/vi/vi.cpp#L81)

## Optional library, content and launcher automation

| Joey64 mechanism and evidence | Pinch64 coverage and disposition |
| --- | --- |
| The Android Storage Access Framework tree is enumerated on launcher start, daily, on request or when folders change. The scan rehashes changed URI/size/mtime entries and indexes them in SQLite. Unreachable folders keep their rows. The scanner retries a suspicious empty listing and the library can grey unreachable titles until access returns. No continuous file watcher was found. Joey64 reports 82 ZIPs in 32 s serial vs 8.8 s with six workers on the Thor. A 7z change moved to the SDK C decoder with memory-aware fallback following Java heap exhaustion. [Refresh](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/LibraryModel.kt#L917-L939) · [Plan](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/ScanPlan.kt#L12-L60) · [Scan](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/LibraryScanner.kt#L65-L113) · [7z change](https://github.com/JoeysRetroHandhelds/Joey64/commit/70f933fbd49c9abde2132293357b5e31754502d2) | **Strengthen** the existing local index in M6-19 [#419][issue419]. Use metadata for discovery and revalidate actual bytes at launch and before ownership or patch decisions. Qualify rename, same-size/time replacement, revoked access, cancellation, aliases and rebuild preserving user history. Keep direct Open independent of the scanner. Use OS notification hints only if useful on measured workloads. |
| Joey64 normalizes cartridge byte order. The catalog uses the RetroAchievements-style MD5 capped at 64 MiB, with whole-file CRC32 for lookups. It hashes disk bytes as read. Locations with one digest coalesce. DAT, header/name and region rules group known retail variants with distinct handling of betas, hacks, translations, ports and homebrew. A tile chooses last played or picked, then most saves/states, then region, release and revision order. Labels can remove tags and rearrange trailing articles. Recents, playtime, favorites, collections, hardware/player/achievement/patch filters and cover choices use the catalog. Saves and overrides can still use the basename, so two revisions can collide despite separate catalog identities. [ROM hash](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/RomReader.kt#L96-L195) · [Database](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/data/LibraryDb.kt#L14-L70) · [Grouping/ranking](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/LibraryArrange.kt#L121-L238) · [Save and cache name](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/GameLauncher.kt#L101-L118) | **Strengthen** #419 around Pinch64's normalized digest and M4-03 medium owner. Keep a chosen revision pinned, make alternate copies and unknown classifications visible, and ask when an absent prior copy or ambiguity affects saves, patches or achievements. **Reject** newest, most-saves or basename selection as authority for ownership, silent substitution or hardware. **Defer** richer recents, playtime and groups until offline relink and rebuild work. |
| Raw/ZIP/7z dispatch uses names and magic, including mislabeled ZIPs, and chooses the first valid ROM. Library starts cache an unpacked copy under the archive name. Deflate64/fallback repairs also rechecked prior ZIPs marked as non-ROMs. External Android launchers pass ACTION_VIEW with granted content URIs. Joey64 ignores untrusted extras, applies ordinary continue preferences and can return to the launcher. v0.2.14 fixed losing the Continue on Play flag on a second external start. [Archive reader](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/ArchiveReader.kt#L10-L87) · [Launcher contract](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/README.md#starting-games-from-a-frontend) · [Second-start repair](https://github.com/JoeysRetroHandhelds/Joey64/commit/54bf53bec2f1fcc9f408bed1e4a55f41bb2dd5a6) | **Adopt** the current [standalone content scope](PRODUCT_ROADMAP.md#compressed-cartridge-loading) under #34 and #370. **Qualify** the 7-Zip beta target against aggregate resource, solid-block and integrity limits. **Strengthen** M4-09 and M6-24 [#424][issue424] with repeat launch, missing grants, untrusted args, equal direct-open identity/owner, and exit/return behavior in a real frontend. |
| Default-on switches fetch covers and cheats. Covers combine a No-Intro/libretro-derived exact table, Joey64 overrides/covers, ScreenScraper MD5/CRC/size and name matching, regional and negative-cache policies and manual covers. Queries can disclose filename/title and hash. Joey64-data excludes game/fan imagery from its GPL. Source datasets also have different terms. [Switches](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/settings/SettingsStore.kt#L26-L59) · [Cover lookup](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/boxart/BoxArt.kt#L292-L358) · [Image rights](https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/boxart/README.md) · [Pinned N64 DAT](https://github.com/libretro/libretro-database/blob/493bd57d76085920649f3e2e07fb14c766fc638b/metadat/no-intro/Nintendo%20-%20Nintendo%2064.dat) · [No-Intro terms](https://datomatic.no-intro.org/terms.html#Data) | **Investigate** a small licensed offline title/revision pilot under #419 and M5-02 [#39][issue39], with user-provided art first. Keep visual associations advisory. **Reject** default network lookup and reuse of the comparator's cover collection wholesale. A later provider needs field-level rights, outgoing-field consent, local overrides, caching/retry limits and offline operation. |
| The library finds authorized 64DD IPL files in folders or archives by known normalized MD5 and identifies missing retail/development IPL. Known disk-to-cart pairs use disk MD5 or title fallback, then select a readable cart by header game code and last use. Transfer Pak discovery uses picked Game Boy folders and copy-based interoperation. These are host UX leads. [IPL validator](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/storage/BiosImport.kt#L19-L78) · [Cart lookup](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/GameLauncher.kt#L77-L92) · [Pairing table](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/GameLauncher.kt#L179-L203) · [GB media discovery](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/GameBoyFiles.kt) | **Defer** these workflows to existing M6-07 and M6-14/15. The separate hardware assignment owns detection and admissibility. The library can find available exact media and offer title suggestions for inspection. It cannot authorize a pairing, media write, original asset distribution or ambiguous save use. |

Joey64 compiles a public compatibility view of Runs, Starts, Broken, Not a game
and Not checked yet from project runs and handwritten notes. The app and data
feed have different release lifecycles. Pinch64's existing M5-02 inventory can
project advisory labels without coupling launch or archive loading to a
service. [Compatibility provenance](https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/README.md#compatibility-page) ·
[Pinch64 content and progress contract](ARCHITECTURE.md#content-progress-and-external-consumers)

## Enhancements, settings and optional resources

| Joey64 mechanism and evidence | Pinch64 coverage and disposition |
| --- | --- |
| Global widescreen and fps start Off and offer When a game has one, plus per-game choices. The feed combines Project64, RMG, FZ/retroben, libretro and Joey64 sources under different licenses, joins code parts and keys on header CRC1/CRC2/country with countryless fallbacks. The first source with eligible entries wins. The app prefers a stable code but can choose WIP when there is no stable entry or substitute another code when a saved choice disappears. An fps code can also select CountPerOp=1. GameShark and its virtual button are implemented. No general exact-base translation patch selector was found in these paths. [Source licenses and keying](https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/README.md#sources) · [Code selection](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/GameExtras.kt#L29-L86) · [Timing side effect](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2610-L2618) | **Adopt** the existing #419 exact-base BPS pilot with explicit ordered recipe and separate progress by default. Verify the declared source byte view and normalized result. **Investigate** later whole-library opt-in for a named category with trusted, versioned recipes, exact revision, tested modes and known conflicts. Show the applied selection and how to undo it. Missing, changed or unqualified recipes can offer authentic play. Changing recipe or progress owner requires a clear choice. **Reject** CRC-only application, WIP fallback and silent substitution. [BPS checksums](https://github.com/Sir-Walrus/Flips/blob/ff216a75df0987047a67d7923567dc4482ce07ac/bps_spec.md#L226-L236) |
| Defaults and sparse global/per-game video/audio/emulation settings use separate stores. Controls and touch supply row/delta mechanisms. The game settings UI summarizes differences, offers reset/copy and can show reasons for Auto values. Readers apply additional policy, as with crop defaults. Session logs separate active widescreen/fps from requested values. Audit 4 fixed effective crop labels and reset coverage for Emulation/Speed rows. [Video values](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/VideoSettings.kt#L261-L301) · [Per-game differences](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/gamesettings/GameSettingsModel.kt#L50-L152) · [Audit fixes](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md) · [Active values](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2910-L2924) | **Strengthen** D22 and M4-08 [#14][issue14] value/reason disclosure and M4-09 UX. Resolve authority per field. Hardware and explicit fidelity/session eligibility bound permissible choices. Durable game intent overrides global defaults within those bounds. Host facts, recommendations and learning apply where Auto delegates selection. Keep session choice separate from durable intent and explicit Auto distinct from inheritance. Show requested and effective values, source and reason. A newer setting invalidates a stale trial. M4-06 owns libretro option negotiation. |
| Experimental texture packs match by internal ROM name and texture checksums. Joey64 accepts GLideN64 .hts/.htc and PNG folders/ZIP/7z, then copies, converts or repackages in background. It can run a pack from a read-only descriptor and move copies to portable storage. v0.2.14 adds per-game/pack warming, LZ4 repackaging and zstd input. Its 5× load claim has no general performance floor. The warm key is pack ID, size and ROM name. Repairs contain conversion crash loops, reclaim part files and prevent GLideN64 overwriting an unreadable source pack. [Pack identification](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/TexturePacks.kt#L91-L123) · [Warm key](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/TexturePacks.kt#L257-L265) · [Staging](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/TexturePacks.kt#L664-L714) · [Conversion repair](https://github.com/JoeysRetroHandhelds/Joey64/commit/ef372622fc412228caf96cbcbf3978ee74cab748) · [v0.2.14](https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.14) | **Investigate** within #420 after faithful output and stable pacing. Require read-only originals, revision/format scope, bounded memory and space, version/digest invalidation and playable native fallback. Measure cold/warm cost, alpha/seam behavior and graphics feedback to identify any guest-visible effects. **Defer** a general pack catalog. |
| RetroAchievements uses session modes, original content hashes and an offline unlock queue. v0.2.14 fixes a disk-only hash. Source implements Hardcore despite the README's Softcore-only summary, retaining widescreen codes and dropping fps codes. Service compliance remains outside this evidence. [Applied modes](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2214-L2238) · [Session start](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2485-L2496) · [Service rules](https://github.com/RetroAchievements/docs/blob/b327e9e241b6e469a433f6fd54805842005eb430/docs/general/hardcore-compliance-requirements.md) | **Defer** standalone integration. Test the actual libretro frontend in #13 first. Keep achievement hashes distinct from effective content/recipe identity. Verify service rules and actual game behavior before claiming integrity. |
| Voice games choose an on-demand, player-approved 41 MB English or 50 MB Japanese Vosk model, with resumable download, size/MD5 validation, staging, removal and retry. The player can continue without voice. Android microphone capture requires permission, processing is local and a silent result prompts another capture preset. A release repair restores the old model after interrupted replacement, although failed old-directory rename can remove the existing copy in the current path. [Consent workflow](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/LibraryModel.kt#L1192-L1265) · [Models](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/voice/SpeechModels.kt#L13-L51) · [Swap](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/voice/SpeechModels.kt#L98-L133) · [Provenance and Apache 2.0 terms](https://github.com/JoeysRetroHandhelds/joey64-data/blob/8af5dc66cbeb0522d514180ca2b9e7b1f65bf493/vru/README.md) · [Mic retry](https://github.com/JoeysRetroHandhelds/Joey64/commit/5219c12a) | **Defer** to existing M6-08 [#399][issue399]. Compare Gopher64's vocabulary selector before any speech dependency. If adopted, require a trusted manifest, strong digests, bounded work and space, optional capture, no-mic fallback and retention of a validated old version until commit. Feed only guest-time recognition results into deterministic sessions. [Gopher64 vocabulary UI](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/ui/vru.rs) |
| The feed conditionally fetches lists with ETag/Last-Modified and keeps copies. The sideload build checks GitHub releases, stages APKs and validates package, length and any provided SHA-256 before handing off to Android's signed installer. Play builds use the store. The app assigns librashader a writable cache. Joey64 also has opt-in reports and prompted state sharing. Its state-ring/outbox audit illustrates the need for distinct ownership and retention of support artifacts. [Feed](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/DataFeed.kt#L17-L82) · [Installer staging](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/update/AppUpdates.kt#L145-L193) · [Channel split](https://github.com/JoeysRetroHandhelds/Joey64/commit/7e374ec4) · [Shader cache](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2637-L2641) · [State ring audit](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/REPORT.md#medium) | **Strengthen** M5-05 [#41][issue41], the existing M3 cache owners and M5-02 offline metadata. Prefer the platform's signed delivery. Require consent, provenance, validation, space, cancellation, publication and removal in each resource's owning package. Keep choices and originals separate from generated caches. **Reject** automatic background installation, a reporting service, prompted state collection and network requirements for ordinary play. |

One M4-08/M4-09 case is a saved 2× preference with a current capability limit.
Use qualified 1×, explain the unmet value and preserve the preference. A newer
manual choice invalidates any pending trial. A startup hint can select within
Auto's bounds. A #419 case removes a trusted recipe and verifies ordinary Open
remains available with its own progress owner.

## Standalone multiplayer automation

| Joey64 mechanism and evidence | Pinch64 coverage and disposition |
| --- | --- |
| The host opens a two-to-four-seat lobby, broadcasts LAN beacons and probes peer addresses and RTT. An eight-character code encodes IPv4 and one of eight ports with a typo check. One-time seat keys bind the lobby/game handoff. Private rooms still attempt NAT-PMP/UPnP mapping. The public switch controls directory listing. LAN/direct paths use no relay. The optional public directory uses Cloudflare Workers/D1 with TTL, address checks, quotas and posted metadata. [Lobby and mapping](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/PlayTogether.kt#L227-L285) · [Address code](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/RoomCode.kt#L3-L29) · [Handoff](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/PlayTogether.kt#L449-L501) · [Public list](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/server/rooms/README.md) | **Strengthen** M6-04 [#412][issue412]. Limit discovery to an explicit networking workflow and permitted interfaces. Allow manual direct connection and distinguish locator, invitation and authenticated identity. In M6-05 [#413][issue413], require consent for router mapping/off-LAN exposure, bounded lease/teardown and direct/LAN fallback. **Reject** default exposure, a public directory and mandatory accounts or services. |
| Lobby and loaded core check ROM MD5. Player 1 supplies six settings covering CPU implementation, instruction timing factor and ratio, extra memory, SI DMA duration and compiled jumps. The core registers controller/plugin parameters and checks periodic COP0 values. It restricts run-ahead, frame skip, state operations, Reset, rewind, speed changes and live cheats, and uses native resolution. At the reviewed head the app can stage saved startup cheats and enhancements, and their host application lacks the live-cheat guard. This is a source-derived mismatch lead pending device reproduction. [Loaded-content check](https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/libretro/libretro.c#L516-L579) · [Sync coverage](https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-core/src/main/netplay.c#L1342-L1384) · [Restrictions](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/NetplayInGame.kt#L72-L86) · [Startup cheat staging](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2529-L2534) · [Host startup](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L3488-L3496) · [Live guard](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L3689-L3706) | **Strengthen** existing D24 preflight in #411/#412 and test inconsistent enabled startup codes on the same ROM. Agree loaded content, ordered modifications, compatibility version, assets/media, hardware, input protocol and deterministic settings before disclosing progress or simulating. Qualify host presentation independently where guest effects are equivalent. |
| Automatic rollback shipped in v0.2.8. The room picks the minimum advertised depth if peers qualify, or uses shared delay. It uses one frame of delay in rollback, bounded snapshots, predicted input, concealed replay and holds. Delay mode starts from TCP RTT estimates, makes bounded future adjustments and uses UDP resend/request. Depth 12 requires Adreno 730+ with CPU/RAM guards that accept missing readings as zero. In Joey64's Mario Kart 64 tests at 45 ± 25 ms, the two Portals had 0.44–0.75 ms state costs and 14–16 ms worst frames. RP5 and RG477M had 2–2.8 ms and 17–49 ms, with 71–102 stutters/min as a joiner. These are project-reported handheld results. [Rollback change](https://github.com/JoeysRetroHandhelds/Joey64/commit/cfc74e8071c5b6dbb1a7929d78e018690c0c0fba) · [Policy and measurements](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/RollbackCap.kt#L5-L40) · [Negotiation](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/netplay_server.cpp#L579-L618) · [RTT startup](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/netplay_server.cpp#L506-L537) · [Host replay ring](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1858-L1887) | **Investigate** M6-03 [#411][issue411] and #413 using explicit delay-only control and GGRS trial. Measure checkpoint and total replay cost, tail deadline headroom and memory per peer under sustained workloads, including graphics visibility. Qualify joint fallback at an agreed boundary. Keep delay available where headroom is unknown. Compare equivalent packet traces without inferring capacity from a SKU or average FPS. |
| Resends, readiness failures, host/peer leave, joint pause and out-of-step messages are implemented. Participant reconnect remains unimplemented. Audit 4's room restart was fixed by deferring changes and local failed-start feedback was added, with a peer timeout still documented. Audit H1's joiner save overwrite was fixed with publication suppression for players 2–4, peer-checked in one Mario Kart 64 room. Player 1 still supplies and can publish ordinary progress, including a joiner moved to player 1. The core sends Controller Pak and cart save buffers. Write suppression alone cannot prove informed sharing or confirmed-only output. [Rejoin status](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/NetplayInGame.kt#L89-L107) · [Audit repairs](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md) · [Save fix](https://github.com/JoeysRetroHandhelds/Joey64/commit/a5c515b6abf866d6d7ed2a7a7be2f3c00b80b41f) · [Write role](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1360-L1393) · [Movable seats](https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/netplay/PlayTogether.kt#L432-L444) · [Save sync](https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-core/src/main/netplay.c#L1279-L1336) | **Strengthen** #412 and M4-03 [#36][issue36] session isolation. Keep media initialization, durable commit/export and sharing authorization independent of seats. Test absent joiners, acknowledged saves followed by disconnect, resends, cancelled starts, stale assignments, both original profiles and confirmed-only publication. **Defer** authenticated rejoin/recovery to #413, with agreement on the state/input frontier and a bounded exit on failure. |

Joey64 complements existing Gopher64/GGRS, RMG and RetroArch research.
Gopher64 and GGRS match the Rust integration more closely, while mixed
seats, canonical checksums and effects still need qualification. Use the
existing staged harness, then direct/LAN, then optional internet and recovery.
M4-06 retains frontend networking ownership and verifies guest compatibility
and isolated persistence where the frontend selects the mode.
[Pinch64 multiplayer contract](MULTIPLAYER.md) ·
[Gopher64 session](https://github.com/gopher64/gopher64/blob/adcde0fb76c13d9d0d0e5a985c7623b5e87420cf/src/netplay.rs) ·
[GGRS candidate](https://github.com/gschup/ggrs/tree/5ad0e634f98ddb7dd80aff9329a4b454e8945b45)

## Roadmap ownership and open evidence

Each finding above proposes adoption, strengthening, investigation, deferral
or rejection through an existing work package. The principal outcome is a
more precise launch, recovery and qualification contract with one policy
owner per decision. Current implemented Pinch64 behavior, planned acceptance
and comparison results are scoped in the [implementation plan](IMPLEMENTATION_PLAN.md)
and [test contracts](TESTING.md).

| Placement | Already covered and still to deliver |
| --- | --- |
| M2 and M3 | Modeled machine, normalized identity, explicit scheduling and renderer adapters already establish diagnostic entry points. Keep active machine fixes with their current owners. Use #8–#10 for demonstrated host/control and graphics bottlenecks, #2/#5/#32 for native execution and #6/#7 for conditional code cache/preparation. Route scoped failure reproductions through #38 and the affected owner. |
| M4 | #34 owns required guest hardware under the integrated [automatic hardware roadmap](HARDWARE_RESEARCH.md), including entirely offline launch. #35 owns controls and seat recovery, #36 ordinary progress and qualified continuation, #11 clocks and audio, #14 one host quality/startup policy, and #370 the standalone explanation and player journey. #12/#13 own their platform or frontend decisions. #37 already stages optional rewind/runahead after restore and effects qualification. |
| M5 | #38/#39 own evidence cohorts, regressions and exact scope. #40 compares pinned default and equivalent paths. #15 qualifies sustained and adaptive behavior, and #41 verifies the shipped artifact and recovery/upgrade. The current PC beta keeps its declared scope. |
| M6 | #411–#413 own deterministic local simulation, LAN/direct and optional assisted networking, respectively. #418 draws on qualified media formats and save ownership for migration. #419 stages optional local discovery and the first verified patch recipe. #420 owns richer presentation and related asset formats. #423/#424 retain accessibility and launcher pilots. #398/#399/#405/#406 keep Game Boy media, voice and DD resources under their separate hardware owners. |

Uncertainties that materially affect delivery are the largest correctness-safe
control set on the selected renderer, real PC pacing and device recovery, exact
retail compatibility and false-positive rates, cross-emulator save fixtures,
and costs of optional assets and platform-specific paths. Resolve each with
its existing package and the [qualification protocol](TESTING.md#automatic-behavior-qualification).
Reconsider an additional renderer, data service, optional metadata field or
platform mechanism only for a measured user-visible gap with clear ownership
and a maintained fallback. Public Joey64 artifacts do not settle license
compatibility of all derived data, wholesale driver redistribution or
guest-state equivalence.

[joey-gamedb-schema]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/README.md
[joey-gamedb]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/gamedb/games.json
[joey-host-rules]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L3324-L3445
[joey-host-patch]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L2810-L2882
[joey-core-rom]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-core/src/main/rom.c#L49-L374
[joey-core-overview]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/README.md
[joey-compat-export]: https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/compat/games.json
[joey-core-release]: https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.14
[joey-cart-jit]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/19eff8ca0582be21dfac64efe25d1fa8c2082c8f
[joey-futureshock]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/6c48a2c2396a0916faf7498af7f2757cb6f8b4ee
[joey-qb]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/c44e2d755164f7c7d3e996257865892ce9fd8114
[joey-pi-drop]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/669f4df30ca5607c5f226fd80d238828676ef5e7
[joey-last-impact]: https://github.com/JoeysRetroHandhelds/Joey64/commit/a91a2a881e10837c5e59cf030ebb05de4aab866c
[joey-disk-fix]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/DiskFixes.kt
[joey-ipl-revert]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/a41be3eeb030c9bf6a37639426f741c71f00d62c
[joey-rdp-import]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/5cc1c9db443a733153517ee782d3b6c2683881ba
[joey-upstream-tracking]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/upstreams.json
[joey-foir]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/28100d011e800ff42de6804a8cf2a5e48f2fad7b
[joey-repeat-logic]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-video-paraLLEl/rdp.cpp#L1940-L1955
[joey-repeat-history]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/92fe5c3ce54ce863bcf01bf9edc06f7268ecf9f3
[joey-sync-window]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/adafe99ed5b613b7a4598bcafd0286aace81c02c
[joey-sync-split]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/1fab880d2983594b360f29ed881183e7de6583c7
[joey-dma-audit]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/4108572cf45d214df826758c1f4161a98b55e3bc
[joey-narrow-guard]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/e543ab02ac90b0f98f7c69fb8d5946cb23a65d10
[parallel-n64-dma]: https://github.com/libretro/parallel-n64/commit/0539446e6a4e5139de216c99405e13198af7be22
[joey-differential-upload]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/fc1bedacd800c7d59ec7fb2ce2c96fddc487fe84
[joey-fills]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-video-paraLLEl/parallel-rdp/parallel-rdp/rdp_renderer.cpp#L3633-L3734
[joey-perf-notes]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/CLAUDE.md#L112-L146
[joey-enhanced-renderer]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-video-paraLLEl/parallel-rdp/parallel-rdp/rdp_renderer.cpp#L4743-L4780
[joey-rsp-port]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/ffb9856e964feb2177eccf3bf8e6abb8af06ccda
[joey-beebono]: https://github.com/beebono/parallel-rsp/tree/3d0dc10bb6c948374e983e1ef733155b0b898841
[joey-drc-list]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/90399dfa96f70c398c22a4b355016fd80a5f27b4
[joey-pipe-save]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/95a401dfe199065a10101e80ec965e0a76907f79
[joey-pipe-backoff]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/b14c3284aef4efe612dbaf12729b596cedd4a761
[joey-known-first]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/a8ee0a07547fe09a38608c09ea7e136c4fc5bdb9
[joey-memory]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/311200b9f3b1488f88fa502e989e9f4db5ca17e0
[joey-mali-wait]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/612fa80a6dc116a3bcbd6d36fa999f502b16652c
[joey-rsp-alignment]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/15663f4227d326a0e17729f0121dfe9e136f60ce
[joey-dma-harness]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-rsp-paraLLEl/tests/dma_diff.sh
[joey-dma-access]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-rsp-paraLLEl/rsp/cp0.cpp#L274-L300
[joey-core-build]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/.gitlab-ci.yml
[joey-game-renderer]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/GpuRules.kt#L285-L355
[joey-gpu-commands]: https://github.com/JoeysRetroHandhelds/Joey64/commit/1ed9bd5327379b77e087202ce7e45ba6fdc937c7
[joey-primitive-limit]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/ce93bf3d046adc9320695a181c02079bdef25a17
[parallel-rsp-dma]: https://github.com/libretro/parallel-rsp/commit/0c2340ba949482133b9f475aec08604b3a1ad781
[parallel-rdp-key]: https://github.com/Themaister/parallel-rdp/commit/9bfec8c1d2fc6721abf5ba5c27a83b9793111a29
[joey-rdp-source-marker]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/5cc1c9db443a733153517ee782d3b6c2683881ba/mupen64plus-video-paraLLEl/parallel-rdp/COMMIT
[standalone-rdp-source-marker]: https://github.com/Themaister/parallel-rdp-standalone/blob/388d70f5835b352d841d9d9e5a08c5de01470f41/COMMIT
[j-save]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1352-L1405
[j-save-clock]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L2754-L2758
[j-signal]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1407-L1483
[j-save-options]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/saves/SavesSettings.kt#L36-L63
[j-recover-timer]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2848-L2862
[j-background]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L4892-L4909
[j-recover-file]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/states/GameStates.kt#L500-L617
[j-stage]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/states/GameStates.kt#L273-L380
[j-quit]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L3863-L3894
[j-undo]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/states/GameStates.kt#L65-L110
[j-undo-load]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/states/GameStates.kt#L433-L460
[j-backups]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/saves/SaveBackups.kt#L39-L142
[j-restore]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/saves/SaveManager.kt#L72-L112
[j-space]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/saves/NoSpace.kt#L20-L70
[j-move]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/storage/DataFolderMove.kt#L48-L119
[j-sync]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/storage/DataFolders.kt#L133-L269
[j-zip]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/saves/AppBackup.kt#L96-L152
[j-audit-a]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/app-parts/partA.md#L27-L43
[j-switch]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L3962-L3996
[j-teardown]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L5023-L5031
[j-audit-b]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/app-parts/partB.md#L7-L32
[j-sync-test]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/test/java/com/joeysretro/joey64/launcher/storage/SrmSyncTest.kt#L108-L203
[j-audit]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/REPORT.md#L30-L83
[j-exit-log]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/LogFiles.kt#L173-L193
[j-launch]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/README.md#L240-L269
[j-gb-save]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/GameBoyFiles.kt#L177-L226
[j-audit-fixes]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md#L7-L33
[j-map]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/AutoMap.kt#L6-L145
[j-pad]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/PadDevices.kt#L16-L154
[j-pad-assignment]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L4200-L4252
[j-pad-reconnect]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L4292-L4439
[j-pad-tests]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/test/java/com/joeysretro/joey64/controls/NewPadCardTest.kt#L18-L91
[j-touch]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/touch/TouchLayer.kt#L107-L167
[j-tv]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/tv-guidelines-audit-2026-11-11.md#L83-L101
[j-triggers]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/TriggerKeys.kt
[j-calibration]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/Controllers.kt#L172-L205
[j-feel]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/StickFeel.kt#L28-L90
[j-control-store]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/controls/ControlsStore.kt#L99-L190
[j-onboard]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/LauncherActivity.kt#L515-L546
[j-import-ui]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/screens/ImportScreen.kt#L62-L99
[j-ra-import]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/RetroArchImport.kt#L35-L129
[j-ra-plan]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/RetroArchImport.kt#L145-L237
[j-readme]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/README.md#L136-L140
[j-fz-find]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/FzImport.kt#L62-L125
[j-fz-flat]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/FzImport.kt#L136-L172
[j-fz-convert]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/FzSaves.kt#L19-L68
[j-fz-real]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/test/java/com/joeysretro/joey64/launcher/library/RealFzSavesCheck.kt#L11-L42
[j-signal-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/f4f8571ead667793a31d58ac00e48eb944393fe8
[j-background-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/5da4eba2e948aea96d9598cd3a0fcfda22820eda
[j-continue-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/8e8928a5dea8c702c6b6ad2e9a46b8c06d6d23be
[j-switch-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/3fd43cdf6e405cd11bb71d4f118aa2e3da4d808f
[j-backup-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/9843bc07f07b4bdc1632a9333b469fbbd32c39ad
[j-thumb-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/82b38b3b29a0eec9bb2cab52500a8141c7144d0b
[j-toggle-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/097ff4194177f824f2d2cfeb7974cada49459a2d
[j-orientation]: https://github.com/JoeysRetroHandhelds/Joey64/commit/d2386e757602c3c3808d08ca90b2da08bd51de33
[j-shader-history]: https://github.com/JoeysRetroHandhelds/Joey64/commit/595829ea0b1322262c2b2e149aa5be9a0f9e91ad
[sdl-gamepad]: https://github.com/libsdl-org/SDL/blob/4efb4a0d95e8187a77f2574d197e6843e483c5bf/include/SDL3/SDL_gamepad.h
[j-label-issue]: https://github.com/JoeysRetroHandhelds/Joey64/issues/17
[j-recover-tick]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2975-L2982
[j-fz-clash]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/launcher/library/FzImport.kt#L42-L50
[issue11]: https://github.com/boburning/pinch64/issues/11
[issue12]: https://github.com/boburning/pinch64/issues/12
[issue13]: https://github.com/boburning/pinch64/issues/13
[issue14]: https://github.com/boburning/pinch64/issues/14
[issue36]: https://github.com/boburning/pinch64/issues/36
[issue39]: https://github.com/boburning/pinch64/issues/39
[issue41]: https://github.com/boburning/pinch64/issues/41
[issue370]: https://github.com/boburning/pinch64/issues/370
[issue399]: https://github.com/boburning/pinch64/issues/399
[issue411]: https://github.com/boburning/pinch64/issues/411
[issue412]: https://github.com/boburning/pinch64/issues/412
[issue413]: https://github.com/boburning/pinch64/issues/413
[issue419]: https://github.com/boburning/pinch64/issues/419
[issue420]: https://github.com/boburning/pinch64/issues/420
[issue423]: https://github.com/boburning/pinch64/issues/423
[issue424]: https://github.com/boburning/pinch64/issues/424
[app]: https://github.com/JoeysRetroHandhelds/Joey64/tree/fab37cc9e386797db19f2d62d8068ca1ec3df150
[core]: https://github.com/JoeysRetroHandhelds/joey64-core/tree/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba
[release]: https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.14
[bundle]: https://github.com/JoeysRetroHandhelds/Joey64/blob/415f089587b584c13261b9bca54f292a78b98b28/core-version.txt
[core-release]: https://github.com/JoeysRetroHandhelds/joey64-core/tree/8335df12fb0072a479bbbc34190ee9d21a87f312
[data]: https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/README.md
[data-feed]: https://github.com/JoeysRetroHandhelds/joey64-data/tree/8af5dc66cbeb0522d514180ca2b9e7b1f65bf493
[compat]: https://github.com/JoeysRetroHandhelds/joey64-data/blob/6a113d7e75f3954385cfa3596023011077f145ff/compat/games.json
[audit]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/REPORT.md
[fixes]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/docs/audit4/FIXES.md
[history]: https://github.com/JoeysRetroHandhelds/Joey64/releases
[pinch]: https://github.com/boburning/pinch64/tree/32dcc2211930db871b21c77cedb23844b9aa6b4d
[project]: https://github.com/users/boburning/projects/3
[core-readme]: https://github.com/JoeysRetroHandhelds/joey64-core/blob/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/README.md
[upstreams]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/upstreams.json
[notes]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/CLAUDE.md
[tests]: https://github.com/JoeysRetroHandhelds/Joey64/tree/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/test
[build]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/build.gradle.kts
[workflows]: https://github.com/JoeysRetroHandhelds/Joey64/tree/fab37cc9e386797db19f2d62d8068ca1ec3df150/.github/workflows
[core-tests]: https://github.com/JoeysRetroHandhelds/joey64-core/tree/cb4ff9ee3689a4c71ca660dbf710e0aa686b65ba/mupen64plus-rsp-paraLLEl/tests
[start-gpu]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L670-L901
[gpu-rules]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/GpuRules.kt
[a635]: https://github.com/JoeysRetroHandhelds/Joey64/commit/fab37cc9e386797db19f2d62d8068ca1ec3df150
[gpu-watch]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L1072-L1208
[swap-fix]: https://github.com/JoeysRetroHandhelds/Joey64/commit/8e8324fa
[gpu-speed]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/GpuSpeed.kt
[gpu-order]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/GpuOrder.kt
[ranking]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/driver-order.py
[scale-cap]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/MainActivity.kt#L2065-L2112
[ff]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L2065-L2215
[sched]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1609-L1859
[clock]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/gpu_clock_pin.cpp
[thermal]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/thermal.cpp
[hint]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/perf_hint.cpp
[drivers]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/devtools/drivers/bundled.json
[user-drivers]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/UserDrivers.kt
[refresh]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/java/com/joeysretro/joey64/video/ScreenRefresh.kt
[pacing]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/vk_context.cpp
[surface-fix]: https://github.com/JoeysRetroHandhelds/Joey64/commit/c09f8393
[frame-delay]: https://github.com/JoeysRetroHandhelds/Joey64/commit/234ea7ff
[audio-open]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/audio_out.cpp#L23-L202
[audio-queue]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/audio_out.cpp#L220-L317
[audio-grow]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/audio_out.cpp#L332-L377
[audio-close]: https://github.com/JoeysRetroHandhelds/Joey64/commit/69bf1690
[sound-stats]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/app/src/main/cpp/libretro_host.cpp#L1210-L1235
[paced-change]: https://github.com/JoeysRetroHandhelds/Joey64/commit/b487f411
[sdl-video]: https://github.com/libsdl-org/SDL/blob/4efb4a0d95e8187a77f2574d197e6843e483c5bf/include/SDL3/SDL_video.h
[sdl-audio]: https://github.com/libsdl-org/SDL/blob/4efb4a0d95e8187a77f2574d197e6843e483c5bf/include/SDL3/SDL_audio.h
[adpf]: https://developer.android.com/games/optimize/adpf
[swappy]: https://developer.android.com/games/sdk/frame-pacing
[release-12]: https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.12
[release-13]: https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.13
[release-9]: https://github.com/JoeysRetroHandhelds/Joey64/releases/tag/v0.2.9
[joey-14]: https://github.com/JoeysRetroHandhelds/Joey64/issues/14
[main-bundle]: https://github.com/JoeysRetroHandhelds/Joey64/blob/fab37cc9e386797db19f2d62d8068ca1ec3df150/core-version.txt
[joey-far-fix]: https://github.com/JoeysRetroHandhelds/joey64-core/commit/9e23b3d0ad654b69de2fe45b25e0cd8a69aabdb8
