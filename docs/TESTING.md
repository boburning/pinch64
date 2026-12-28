# Testing and qualification

Test the observable machine and host contracts, with enough independent evidence
to support each claim. This document defines the strategy; no emulator or
performance result exists merely because it appears in the plan. The `Required`
job's checks are listed in the [CI contract](DEVELOPMENT.md#ci-and-merge-contract);
passing them is merge evidence, not feature or hardware acceptance.

| Claim or task | Start here |
| --- | --- |
| Choose a useful test boundary | [Focused test selection](#choose-the-smallest-useful-boundary), [independent expected results](#evidence-and-independent-expectations), [validation integrity](#validation-integrity) |
| Execute a public diagnostic | [Case runner and negative control](../cases/README.md), [reference stepping and image inspection](REFERENCE_DIAGNOSTICS.md), [conformance baseline](#nemu64-test-baseline) |
| Boot an image or run VI fields | [Cold boot](#cold-cartridge-boot-diagnostic), [headless fields and JSON report](#headless-cartridge-field-runs) |
| Prove native CPU execution | [Native diagnostic commands and report fields](#opt-in-cranelift-cpu-diagnostic), [shared execution qualification](#shared-execution-and-native-qualification) |
| Support a performance or host claim | [Host scope](#current-host-verification-scope), [compatibility](#compatibility-and-regressions), [measurements](#measurement-and-control-evidence) |

## Current host verification scope

Use applicable build and execution evidence from capable authorized local or
cloud runners for routine development, review and merge. The
[owner's PC](#development-targets-and-release-qualification) remains the reference
for hardware-specific gameplay, graphics, input/audio and performance claims.
Record the exact OS, driver, backend, frontend and workload exercised.

Qualify the changed boundary with its actual capabilities. A compatible cloud
host can execute a native diagnostic; a JIT claim also requires the generated
code to run. Report cross-builds, simulated/emulated execution, native
execution, adapter/driver checks and performance separately. Renderer-dependent
checks exercise a real renderer. Missing capabilities end the affected run
with an explicit non-pass outcome.

Preserve ARM64/Android portability through explicit boundaries, cross-builds
and useful execution. Steam Deck, Android devices, additional ARM64 machines
and H700/RK3566 handhelds are outside the current PC progression and release
gates. Each host's product and performance scope remains provisional until
qualified. Use the [host inventory](#development-targets-and-release-qualification)
for reported device availability and the [portable workflow](DEVELOPMENT.md#portable-local-and-cloud-development)
for suitable runners.

Keep defaults within demonstrated coverage, with qualified fallbacks or
experimental scope for uncertain host paths. Repair or contain known
correctness or data-safety defects. Record pending host checks, then continue
independent PC work against the accepted behavior.

### Validation operators

An authorized, capable agent or a person may perform any validation procedure,
including interactive, listening, controller, accessibility and usability checks
previously described as manual or requiring human or owner validation. The
operator does not limit the evidence level. No validation check requires the
owner's attendance or personal sign-off merely because of its operator wording.

Qualify the observation the claim needs. Use the delivered path and applicable
host, input, output, storage or assistive-technology endpoint. Record the method,
capture point, independent expectations and limits. An agent may assess sound
captured from the real playback endpoint, operate the actual UI, verify ordinary
save/cold return, and assess instrumented controller or rumble observations.
Guest PCM, dummy/file audio, virtual input and software rumble acknowledgements
establish only the boundaries they exercise; they do not stand in for an
unobserved physical endpoint. Choose observations sufficient for the existing
claim, without adding an unrelated device matrix.

An unavailable required device, capture or observation leaves that check pending
for a capable runner; it does not create a human-only task. Historical missing
evidence remains missing until a qualifying run supplies it. A fresh evaluator
may be an agent. Existing independent-review requirements still apply, and an
automated route or unsupported assertion alone cannot establish a player judgment.
This validation authority does not replace owner decisions about product scope,
cost, privacy or publication.

### Verify a change on another host

Start at the [smallest useful boundary](#choose-the-smallest-useful-boundary).
A CPU or RSP semantic change usually needs no second host. Use software
Vulkan for reproducible renderer checks and the affected native driver for
device claims. For memory visibility, exercise the relevant imported and
mirrored paths with the same guest inputs. Check [actual selection](GRAPHICS_STRATEGY.md#capability-and-automatic-selection)
after creation or rebuild, since a request can fall back.

The [Vulkan driver check](../tools/package/README.md#vulkan-driver-check)
packages selected 1× integration fixtures for another PC. Keep the archive
digest and local report together. Separate a contributor's exact renderer
result from host publication, Slint presentation, libretro negotiation and
player qualification.

Use an available trusted local launcher or a separate native checkout.
Resolve a ref once and record the commit and submodule pins. For working
changes, explicitly select the on-disk overlay, including tracked edits,
deletions and intended new source files. Exclude private content, credentials
and build products. Verify the exported file manifest against the source
and target. Isolate Cargo final and intermediate directories, CMake outputs
and writable profiles between worktrees. A pinned control cannot verify an edit.

Record the executable digest, target, build options, command, input and
observed completion. Check that the intended test ran and record the actual
device, driver and RDRAM mode for rendered runs. For a backend comparison,
validate each expected backend separately and preserve all comparable guest
observations. Keep the ordinary build comparator strict.

Use the affected adapter for interaction claims and the installed artifact
for packaging. Standalone interaction checks follow
[Slint W4](SLINT_MIGRATION.md#5-work-packages-and-execution-order).
Keep older Qt and SDL diagnostic results tied to the tested adapter.
For [game compatibility](#compatibility-evidence-levels),
use an authorized route with isolated saves. Offscreen output and captured
PCM leave physical delivery and [player experience](#player-experience-measurement-and-release-budgets)
open. Record missing checks with the owning issue.

## Optional Android development on the PC

The owner approved documenting this optional route on December 7, 2026. Android
Studio's [Android Emulator](https://developer.android.com/studio/run/emulator)
and Android Virtual Devices (AVDs) can support M1-04 preparation, later M3-06
resource integration, and M4-05 workflows as useful behavior becomes available.
Installing, configuring, or successfully running an AVD is **not a requirement**
for M0, M1 exit, routine development, merge, shared milestone progression, or the
PC release. The route can be deferred; record missing coverage and continue the
applicable PC work. This does not remove ordinary core/build checks or establish
Android release qualification.

When this route is used:

1. Select compatible SDK, Emulator/system-image, and native build inputs at their
   first use under the [dependency policy](DEPENDENCIES.md). Keep AVD data and
   development saves isolated. Start with a configuration answering a concrete
   integration question rather than a mandatory Android CI/device matrix.
2. On the owner's x86-64 PC, prefer an x86_64 Android image with matching native
   libraries. ARM64 Android artifacts remain separate cross-build outputs.
   [Android ABIs](https://developer.android.com/ndk/guides/abis) distinguish these
   targets. Use the supported [acceleration setup](https://developer.android.com/studio/run/emulator-acceleration):
   Ryzen SVM/AMD-V with Windows Hypervisor Platform on Windows, or KVM on Linux.
   An ARM image on an x86-64 PC does not use that matching-architecture VM
   acceleration. No installed tooling or working AVD is claimed by this plan.
3. Exercise the implemented Kotlin/native loading boundary, settings and input,
   system file access, surface/activity recreation, and controlled background,
   restart and recovery scenarios. Report the actual image/API level, ABI,
   graphics backend and tested behavior. A device-profile name does not reproduce
   that phone's hardware or manufacturer-specific behavior.
4. Attempt [Vulkan integration](https://developer.android.com/ndk/guides/graphics/getting-started)
   only against the capabilities the AVD actually exposes. Missing renderer
   features leave that path unverified; other useful checks can continue. A
   dummy renderer, disabled Vulkan, or desktop-only rendering cannot qualify
   the Android Vulkan path.
5. A [16 KB x86_64 AVD](https://developer.android.com/guide/practices/page-sizes)
   is another optional focused check for native-library loading and page-size
   assumptions. Record actual runtime page size, library/package alignment, and
   compatibility-mode use. It does not establish native ARM64 or physical-device
   16 KB support.

AVD execution can expose Android integration defects and exercise the backend
actually built for it. It does not establish native ARM64 JIT execution, a
physical mobile GPU/driver result, sustained phone performance, battery cost, or
physical input/audio latency. The [optional owned phones](#development-targets-and-release-qualification)
may provide narrowly scoped evidence later, without becoming required hardware.
Do not infer current Android-version, 16 KB, or Vulkan support from their names.

## Choose the smallest useful boundary

| Risk or contract | Preferred evidence |
| --- | --- |
| CPU/RSP arithmetic, decode, flags, exceptions | Focused semantic cases with independently specified expectations |
| Guest timing, DMA, interrupts, memory/cache visibility | Deterministic machine diagnostics and ordered guest observations |
| Execution backend transitions | The same covered case through reference/IR/native paths, with actual executed-backend evidence |
| Program information and native specialization | Wrong/stale metadata, changed code and unknown targets; independently specified effects and ordinary continuation at every claimed boundary |
| RDP/VI state and integration | Existing paraLLEl-RDP tests/captures plus focused memory, timing, scanout, and restore cases |
| Saves, snapshots, unfinished operations | Round-trip and continuation cases at meaningful boundaries, including pending work |
| Unsafe/FFI, executable memory, resource lifetime | Focused boundary/recovery checks on the affected real host |
| Desktop, Android, and libretro ownership | The actual adapter/runtime for the changed lifecycle, callback, storage, or negotiation contract |
| Performance and automatic quality | Reproducible measured workloads, trace-based policy tests, and qualified real-host controls |

Keep deep cases with the behavior owner. Add another layer when it exposes a
distinct integration failure. Compilation does not prove execution; executing
only a reference fallback does not qualify native code. A desktop diagnostic does
not qualify Android lifecycle, and a mocked frontend does not qualify libretro
negotiation. Cross-compilation does not prove native ARM64 execution. The table
describes evidence for the corresponding claim, under the current host scope;
missing non-PC evidence leaves that claim pending without blocking PC work.

## Evidence and independent expectations

Use hardware observations, reliable primary specifications, and independently
derived cases where available. Identify provenance and limits. A reference engine
and JIT sharing semantic lowering can establish agreement but may share a bug.
Another emulator's output is useful comparison evidence, not automatic hardware
truth. Distinguish demonstrated behavior, documented expectations, and hypotheses.
Record the relevant source revision/section, fixture origin, or measurement
conditions for consequential expectations. A separately prompted agent can still
repeat the same mistaken assumption; different model names do not supply an
independent oracle. If sources conflict, preserve the disagreement and qualify the
claim instead of treating the most convenient result as hardware truth.

`pinch64 cartridge boot --engine integer-ir` selects the executable integer IR
for covered instructions and uses reference execution for other words. The
result reports the retired instruction count for each path. A reference fallback
that faults before retirement only contributes its normal stop reason. Compare
both modes using the same image and stop boundary. Directed tests additionally
check independently encoded operands and results, event delivery before a live
delay slot, and exact continuation after switching engines on restore.

Do not compute expected results with the production implementation or duplicate
its algorithm in a test. Small explicit examples, independent golden values, and
algebraic/invariant properties can each be useful. Property generation and fuzzing
should target a defined boundary; optional solver assistance must resolve a real
uncertainty rather than becoming a universal proof prerequisite.

Run the cartridge dump properties with
`cargo test --locked -p pinch64-core --test properties cartridge_properties::`.
They use bounded, fixed-seed inputs and independently encoded dump formats.
Failures report the shrunk input without writing to the checkout. Preserve a
useful minimized input as an explicit regression case.

For a consequential regression, demonstrate that the case rejects defective
behavior when practical, then verify the fix. A setup failure does not demonstrate
that an assertion works. Preserve a reproducible diagnostic or input and describe
the affected contract. Unknown or unsupported behavior must not silently report
success.

### Resolve a hardware question

Start with the first disputed observation. For example, a total cache refill
cost cannot establish whether an interrupt can land during the refill.

1. Check [existing timing measurements](#timing-model-qualification), including
   Accu64, and the [nemu64-test baseline](#nemu64-test-baseline). Match the
   initial state, stimulus, units and observation point. Distinguish a test
   author's expectation from a measured console result. The
   [signed DIV regression](../crates/pinch64-core/tests/cpu/reference_hi_lo.rs)
   shows how to reuse a recording offline.
2. For a gap, reduce the failure to a public case or authored probe. Consult
   [Peter Lemon's examples](https://github.com/PeterLemon/N64) where relevant.
   Reuse [headless output capture](#cold-cartridge-boot-diagnostic) for guests
   that support IS-Viewer. Compare reference and optimized execution at the
   same boundary, confirming which operations actually ran natively. Exercise
   a known wrong result or nearby control to check that the case distinguishes
   the competing explanations.
3. When a comparison would guide the next experiment, pick one relevant path.
   Examples include ares for system behavior, CEN64 for a timing hypothesis,
   MAME for a trace where supported, or Angrylion for a raster result.
   Gopher64, Project64 or Mupen64Plus can help isolate a gameplay difference.
   Record revision, settings and shared components such as paraLLEl-RDP.
   Agreement through the same renderer adds no independent pixel evidence.
   Avoid recurring comparisons across the whole list.

For unresolved console timing or video questions, check
[#1421](https://github.com/boburning/pinch64/issues/1421) before requesting
a new run. Give contributors a redistributable probe, setup, control and
exact observation to return. Record source and reuse terms, probe revision
or hash, console region and relevant hardware, boot state, capture method,
raw values or digest, and variation across repeats. Keep private inputs out
of Git. Cite the record on the owning issue. If it contradicts the model,
reopen the behavior there and preserve a minimal offline regression.

**Optional future console runs.** A local runner could upload a probe over
[SummerCart64 USB](https://github.com/Polprzewodnikowy/SummerCart64/blob/main/docs/00_quick_startup_guide.md)
and collect results from an instrumented guest. Buffer timing observations
until the measured interval ends. Record firmware and distinguish flashcart
save and bus behavior from retail cartridges. A framebuffer digest cannot
qualify final VI output. Verify reset, timeout and hang recovery before
unattended runs. Share permitted results for offline replay by local and
cloud runners. Keep the device outside CI.

### Check the changed and preserved behavior

Turn the [intended change](DEVELOPMENT.md#specify-the-change) into a concrete
scenario at the smallest useful boundary. For a repair, pair the regression
case with an unaffected case that rules out an overbroad fix. For example,
refusing a conflicting state protects progress only if the same valid state
can still load with explicit permission where rollback is supported. Check
the resulting progress after cold reopen in each arm.

When a rule holds across many inputs, vary the relevant boundaries with a
directed sweep or bounded property test. Keep independently derived expected
results and retain useful counterexamples. For example, the
[VI stall test](../crates/pinch64-core/src/boot.rs)
(`a_vi_line_becomes_visible_on_its_due_tick_during_a_cpu_stall`) derives the
modeled deadline independently, checks the ticks before, at and after it
without retirement, then compares restored continuation across the deadline.
This checks scheduling under the model. Hardware calibration is separate.

For a changed interface, check the provider's observable response, the
consumer's handling of success and relevant failures, and the real exchange.
A stand-in can isolate one side. Record missing integration evidence against
the affected criterion. Reuse existing cases at their demonstrated scope.

## Validation integrity

Do not obtain a pass by weakening the requirement, assertion, fixture, comparison
field/tolerance, selected cases, required backend, failure propagation, or
completion condition merely to accommodate the implementation. Regenerating a
golden file from the candidate's output does not establish that output is correct.
Missing, skipped, unsupported, or
fallback-only evidence retains its actual meaning even when the process exits zero.

Tests and harnesses can be wrong or brittle. Correct or remove them when justified
by the accepted contract, independent evidence, or an intentional reviewed contract
change. Explain what changed, why the old expectation was unsuitable, and how the
necessary behavior remains checked; preserve any remaining acceptance gap. Flag
material validator/fixture/selection changes in the PR so independent review can
assess them under the accepted policy. Do not freeze incidental copy or internal
structure to avoid changing a test, and do not expand tolerances to hide a real
guest-visible difference.

When changing a consequential comparator, result aggregator, or selector, exercise
the affected failure path as well as success: for example, a deliberately wrong
expectation, a missing required observation, or a selected job failure must not
become a pass. Check the boundary that changed; this is not a requirement for a
new mutation framework or a duplicate full suite. After an escaped defect, repair
the underlying assumption and add or improve the smallest meaningful regression
or diagnostic that would have exposed it.

## Observe the real contract

Declare each automated case's completion condition, required capabilities,
expected observations, comparison rules and provenance before executing it.
Report actual completion separately from comparisons, including omitted or
unavailable fields. Use a tolerance only when the behavior under test justifies
it. Preserve guest-visible distinctions, including relevant NaN encodings and
pixel or memory values, through any normalization.

Assert guest-visible results, ordered effects, and preserved state. Keep exact
checks for bytes, numeric semantics, event ordering, access permissions, structured
errors, code identity, and atomic publication when those are the contract. Let
incidental wording, helper arrangement, unrelated output order, and progress-event
counts change. A coherent behavior may require several assertions; do not split
tests solely to satisfy a count or style target.

Compare canonical state at compatible observation boundaries. Materialize relevant
state held in native registers and synchronize or explicitly represent pending
renderer work. Hashing whichever fields happen to be in a Rust struct does not
prove complete state equality. Inspection must not advance the machine or trigger
guest bus side effects.

Snapshot evidence grows with implemented hardware. Test continuation, not only
serialization equality: pending transfers, interrupt progress, code changes,
resource generations, and rendering history can affect later observations. Do not
serialize host pointers/handles/native stacks as guest state. Test that old work
cannot write restored resources; checking callback generations alone cannot prove
that an earlier GPU job has lost access to memory.

Native execution checks identify entered/executed blocks, attributable guest work,
covered operations, and fallback reasons. Include relevant exits, exception
precision, mapping changes, overlays, instruction-cache visibility, and invalidated
links. RAM writes are not automatically guest instruction-cache invalidations.
Missing optimized coverage must fall back before an invalid effect occurs.
After effects have committed, resume the corresponding partial state without
repeating those effects. A final equal hash cannot excuse a transient wrong
observation. The [shared execution cases](#shared-execution-and-native-qualification)
apply these rules to planned preparation, specialization and service work.

Use existing paraLLEl-RDP comparison/capture tools before inventing replacements.
Retain memory inputs/updates, auxiliary state, VI state, and history required to
reproduce a chosen graphics case. Commands from one frame may be insufficient for
feedback-dependent behavior. A dummy renderer cannot qualify a case needing real
graphics effects.

## Capacity and format boundaries

Apply the [limit policy](ARCHITECTURE.md#limits-and-change-boundaries) to the
affected implementation. Use small controlled cases around a meaningful capacity
boundary, including exhaustion and recovery where supported. Check that changed
host budgets preserve covered guest observations, required work and lifetime
safety. Exercise relevant size/conversion overflow or identity reuse risks without
allocating huge buffers or waiting for a real counter lifetime. Optional trace
truncation stays visible; missing required observations/comparisons cannot pass.

For a persisted or consumed format change, test its actual encoding/decoding path
and declared compatibility policy: a supported old fixture or explicit rejection,
relevant malformed/oversized/unknown inputs, and preservation of active state and
original data on failure. Use upgrade/import/recovery cases when those paths exist.
Verify that invalidating disposable caches/hints preserves ordinary saves and
manual preferences. Respect the real frontend ABI, including libretro's state-size
and buffer rules, rather than assuming standalone resizing behavior applies there.
These checks grow with the owning feature; they do not require a universal codec,
permanent pre-release snapshot compatibility or an exhaustive version/host matrix.

## Reliability and proportionality

Use deterministic synthetic inputs and control application-owned clocks/order
where timing is the subject. Await observable conditions with bounded deadlines;
arbitrary sleeps and whole-test retries do not repair races. Separate host timeout
protection from emulated guest timing assertions. Isolate mutable caches, files,
profiles, and processes, and retain useful failure diagnostics.

When a check fails, distinguish a defect, intended contract change, incidental
coupling, and an environment failure before changing expectations. Report a
retry-pass as intermittent evidence. Disabling a test preserves the missing
evidence and affected acceptance requirement.

Consolidate overlapping cases while retaining unique assertions. Remove tests
that only echo mocks, implementation structure, or upstream defaults without
exercising Pinch64 policy. Use coverage to find unexamined risks, without universal
percentage targets, test-count goals, obligatory mutation jobs, per-game source
assertions, or exhaustive game/host/backend matrices.

Select broader combinations for a concrete interaction risk or milestone gate.
Keep ordinary CI focused; real-host sustained runs and release qualification have
their own cadence. Coordinate expensive runs across workers and reuse results
only while their relevant source, dependencies, configuration, cases, runtime
and claimed behavior still apply. Retain the tested revision and result location
and explain why the evidence carries forward when the candidate changes. Recheck
affected boundaries when relevance is uncertain. The
[CI and merge contract](DEVELOPMENT.md#ci-and-merge-contract) still governs
required checks. Use summaries for green runs and retrieve underlying output
when diagnosing failures or substantiating a material claim.

For a dependency change, inspect the relevant upstream changes and verify the
Pinch64 behavior affected by them. A command-parser update normally needs command
and result checks; a codec/save change needs bounded decoding, compatibility, and
affected recovery evidence; compiler, renderer, or host-interface changes need
focused execution/lifetime evidence at the actual changed boundary. Reuse suitable
upstream conformance, replay, and diagnostic facilities without reproducing their
entire test suite. Compilation and dependency scans do not qualify hardware or
host behavior. Check the headless dependency boundary when the graph can affect
it, and exercise a selected compatible integration before building substantial
code around it. Expand combinations only for a concrete risk or existing gate.
See [dependency updates](DEPENDENCIES.md#updates-and-verification).

### What each CI result establishes

Use the [CI and merge contract](DEVELOPMENT.md#ci-and-merge-contract)
and [workflow definitions](../.github/workflows) for exact commands and
triggers. A focused local check should exercise the changed boundary and
a failure that could escape it. A binding prose change can still need deep
review when the native build is unchanged.

| When | Evidence and response |
| --- | --- |
| Every PR and combined main CI run | The scope log explains selection. Repository checks cover tooling, generated inputs, hooks, workflows, package helpers, site generation, formatting and dependency policy. The Renovate check follows its own input rule. The delivery owner checks the specific attempt and `Required`. |
| Full native CI | The lint job checks supported feature combinations, the core with and without native CPU, headless native RSP and libretro with the native CPU and renderer. Tests exercise the workspace, network rooms, standalone saves and real disk exhaustion. Inspect the actual passing test names, including `a_room_stays_open_if_a_full_disk_is_found_as_it_ends`. Setup and cache hits prove no behavior. |
| Generated-code checks | Keep the Arm64 CPU and RSP long sweeps blocking, including both exact matches and reach counts. Compare generated execution with stepping and independent instruction, exception, timing, invalidation and restoration expectations. Two paths sharing a faulty helper can agree. |
| Windows Slint checks in CI | Every full run tests the interface suite with the Windows fonts and adapters, then opens and closes the development player. A missing Back action must fail `desktop_controls_on_the_semantic_backend`. |
| Full rendered CI | Use the rendered job's public fixtures, import and mirror observations, dispatch lifetime, refusal, synchronization, host, desktop and headless sessions and real write failures. Check the actual RDRAM mode. Software Vulkan does not qualify a vendor driver. |
| Selected platform work | The delivery owner checks Linux Slint controls and X11 guest pixels and SRAM, Windows player semantic controls, save conflicts and installed lifecycle, Windows session execution and storage, the Windows player service without Slint, and Windows libretro offline rebuild, DLL load and guest boot where applicable. A missing Back action must fail `desktop_controls_on_the_semantic_backend` on Linux too. Opening Home cannot prove gameplay or audible output. |
| A superseded main push | The delivery owner follows a successful covering push and proves containment for every squash. A canceled push supplies no baseline. Inspect failed attempts immediately, contain dependent work and verify the repair or revert on combined source. |
| Weekly and manual CI | Both run in full. The repository maintainer triages an advisory under [dependency policy](DEPENDENCIES.md#triage-and-ownership) or routes a behavioral failure to its affected owner with the attempt and reproducer. Extra seeds, compatible sanitizer or Miri runs and device cells need a specific risk or support claim. They cannot replace an affected blocking check. |
| Candidate or release | The release owner checks [exact source eligibility](DEVELOPMENT.md#preview-releases), blockers and tags. Keep both core packages, both player builds, PGO, offline source, reproducibility, Linux AppImage and installed checks, artifact identities and receipts. Stop on missing evidence. Inspect the release plan, build logs and final publication checks before retrying. |
| Asynchronous maintenance | For Pages, the site or release owner checks release routing to main, the generated inventory and the deployed artifact. For Project sync, audit or snapshot failures, the task owner follows [Project reconciliation](DEVELOPMENT.md#project-state-reconciliation) and verifies the live card and receipt before repair. These results do not certify a merge. |

Keep actionable failures with the responsible PR or issue and link the
attempt. Use a fresh handoff when the owner cannot finish. Keep private
games, saves, personal machines and privileged credentials out of PR jobs.

## Agent control and reproduction qualification

Use the [D20 delivery map](AGENT_TESTING.md) and its existing package owners.
M2-07 qualifies reusable control and run evidence; each adapter still qualifies
its real behavior. Reuse current cases/results and virtual-controller tools.
Observe conditions with bounded deadlines under the reliability policy above.

| Claim | Required evidence |
| --- | --- |
| A command completed | Request/session/timeline identity and the actual application or consumed-input boundary. Receipt alone is insufficient; distinguish failure, unavailability and unfinished work. |
| Input worked | Attribute direct guest script, in-process SDL device, OS-visible device or physical input. Match requested state to assignment and sampled guest input; cover neutral/disconnect, concurrent ports and cleanup on the path under test. |
| The UI worked | Select a semantic control and exercise actual UI input/callback routing. Observe resulting state, focus/modal ownership and readiness. Shared session calls may prepare a case but do not prove UI interaction. |
| Output is correct and current | Associate captures with the session/boundary and capture stage. Distinguish guest framebuffer/PCM, composed window, presented output and host audio delivery. Stale frames, dummy devices and unpaced output do not qualify missing host behavior. |
| Progress survived | Use the normal persistence owner, observe commit outcome, stop and cold relaunch into the saved result. Distinguish graceful shutdown, forced termination, checkpoint restore and ordinary-save reload. |
| Lifecycle recovery worked | Exercise the real transition, including actual picker/lifecycle callbacks where claimed; reject obsolete work after replacement or resource recreation and report scoped native/AVD evidence. |
| The requested backend ran | Record executed work, actual backend/device, fallback and missing capabilities. Separate cold/warm, traced/untraced and paced/unpaced results; account for concurrent load in performance claims. |
| A failure is reproducible | A second isolated session follows the report's command with declared public inputs and reproduces a deliberate mismatch, with explicit outcome, expected/actual values and bounded evidence. |

For repeatable guest gameplay, consider a [short archived TAS](../tools/bench/README.md#test-gameplay-with-a-tas-recording)
when a synthetic probe, script or save would miss the interaction. Separate
input delivery, repeatability, a visible consequence of a deliberate control
and agreement with a frozen build. Compare equivalent executions through
guest timing, PCM and final state even when the same inputs arrive. A
changed control can alter later timing. Compare renderer output under its
actual contract and report host presentation separately.

Treat a recording as input. Reference and native paths can share defects,
and external emulators can disagree with hardware. Require independent
technical evidence for an accuracy change. Never adjust guest behavior or
retime inputs to synchronize a recording. Keep ordinary play in performance
and release checks and leave compatibility ratings to their existing criteria.

Use the [public SDL cold-return scenario](../crates/pinch64-desktop/README.md#reproduce-a-save-across-cold-launches)
to check ordinary guest progress through shutdown and relaunch. Reproduce
its deliberate second-boot counter mismatch in a separate isolated run.

When qualifying a writable progress path, test refusal before touching source
or live data. Cover direct and aliased diagnostic destinations, exclusive
staging-file ownership, competing owners, and applicable failure points
before and after replacement. Observe whether the caller acknowledged
replacement, durable commit or failure, then
cold-reopen the original and destination. For a rejected transition, check
that stale frame, audio, accessory and save work cannot publish from the
rejected session. Run the smallest affected real caller and storage contract.

The initial end-to-end check runs two independent isolated sessions without
colliding profiles, writable saves/Paks, devices, outputs or local endpoints.
Exercise a structured startup failure, guest budget exhaustion, cancellation
with held input and a supervised nonresponsive process. Verify owned-resource
cleanup and preserve the last available evidence. Linux CI runs both
checks. In `a_frozen_session_times_out_without_disturbing_its_peer`
the desktop control test stops one of two sessions and acts as supervisor.
Its deadline expires, killing the stopped process ends that connection and
keeps its log, and its stale endpoint names its pid until removed. The peer
keeps stepping throughout. `tools/desktop-control/test_four_ports.py` runs
the four-port runner against a stand-in that hangs before or after
readiness, or answers out of turn. A hung run is `timed_out` and keeps its
startup report and last acknowledgment. Either way the runner kills and
reaps only its own child. Run
`python3 -I -B -m unittest discover -s tools/desktop-control` to check
supervision and the four-port caller's response to missing capabilities.
Pair these caller checks with the [real SDL runs](../crates/pinch64-desktop/README.md#reproduce-a-save-across-cold-launches)
for integration evidence. Unavailable required capabilities cannot pass.
Qualified cold-start replay remains useful without
renderer checkpoints. Broader platform, physical-device and sustained checks
retain their existing cadence and acceptance owners. No universal PR matrix
or new mandatory service follows from this roadmap.

## Timing-model qualification

M2-04 owns the accuracy of the guest clock and device schedule. A deterministic
retirement coordinate and matching reference/IR results do not establish N64
cycle timing. Keep retired work, modeled elapsed guest time and host elapsed
time distinguishable in observations and performance claims. State their units
and the timing model used; do not freeze a diagnostic one-retirement-per-tick
assumption into a durable host or native-code contract as hardware truth.
For real-time Linux claims under WSL, independently check clock agreement
on the actual timed interval with the [opt-in WSL clock evidence method](../tools/bench/README.md#check-wsl-clock-evidence).
A recorded WSL monotonic deficit against native Windows QPC invalidated
earlier wall-time inferences ([#1264](https://github.com/boburning/pinch64/issues/1264#issuecomment-8143926236)).
Do not assume raw always tracks physical time, apply a fixed multiplier,
or use an aggregate agreement to qualify narrower response or pacing
intervals. Native Windows QPC evidence remains separate.

For the claimed workloads, use independently derived or hardware-backed cases
for relevant Count/Compare, VI region/cadence, AI production and DMA/interrupt
ordering. Refine costs, stalls or contention when evidence requires them rather
than imposing a universal cycle simulator. Across a refinement, preserve precise
next-event exits, unfinished transfers and restored continuation on the covered
reference/IR/native paths. Retain the declared semantics of historical diagnostic
fixtures and identify the scope of newer evidence.

For display processor timing (#29, #30, #38), a discriminating control is
[Accu64 LBI1](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md#L1588-L1618).
Match the command stream, masks, VI window and starting state. Compare
DPC_CURRENT, busy flags and raw MI.DP against observations in CP0 Count
units from the same END write. Distinguish raw assertion from CPU delivery.
Hold back one upload size or display condition, then check interrupted
continuation and intermediate game output. A matching final frame can hide
changed input or audio. Pair readback changes with a
[CVR1 coverage control](https://github.com/rcombs/Accu64/blob/8dd51ed714a91d6433e3308465411640b1952449/docs/qualification/rdp-texture.md#L1636-L1675)
where identical visible bytes can yield different later rendering.
For publication, separate two changes by a gap. Check matching and
newer storage in that gap, and the ambiguous filtered read with the
same output. Verify that unchanged edges remain outside the writes.
The ported CVR1 case runs with
`cargo test --locked -p pinch64-headless --features rdp --test cartridge_run coverage_restore`.
CI also runs it and the rendered scenes with
`PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0` (mirrored RDRAM) and with
`PINCH64_RDP_DEFER=0` (immediate publication), separately and together.
CI also runs the host's rendered sessions (`rendered::`), its `render::`
publication and readback tests, and its restore and frontend-device tests
with mirrored RDRAM. The rendered sessions also run with mirrored RDRAM and
immediate publication together.
The default pinch64-rdp and host steps must report imported RDRAM, and
the default host step must report no mirroring.

For fill service, run `cargo test --locked -p pinch64-core --lib dp::`
and `cargo test --locked -p pinch64-headless --features rdp,native-cpu --test cartridge_run restore_between_terminal_current`.
Check [raw DP and terminal CURRENT](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/rdp-raster.md#rdp-rectangle-fill-completion-cost)
separately. Vary draw count at equal area, stride at equal shape, PipeSync
without draws and the pacing of END writes. The authored cartridge checks
that the full framebuffer is already readable at a checkpoint with the
interrupt still pending delivery. Compare the guest's before and after
samples and the complete continuation on a fresh renderer. The native
run must retire generated work between device reads. The choice of field
boundary in this cartridge is specific to the emulator's boot and VI timing.

For [instruction refills before MFC0 Count](ARCHITECTURE.md#cartridge-cpu-timing), run
`cargo test --locked -p pinch64-core --features native-cpu,rdp-output-window --lib -- count_refill a_count_sample_waits_for_publication`.
Compare warm and cold entry at both Count phases. Test sequential
crossings and delay slots targeting the first word and interior of a
line. Check the first register or hot store, the delayed copy and the
closing sample separately. Preserve the opening and closing instruction
lines **and their successors** in unrelated warm timing controls.
Cut during each fill, restore between engines and check deferred RDP
publication. For independent console qualification vary a single cold
line with the read immediately before it, at its start and later in it.
Sweep Compare across the refill and record Cause, EPC, destination and
entry Count. Keep timing placement, absolute service cost and interrupt
acceptance separate.

For CPU timing in SP local memory, run
`cargo test --locked -p pinch64-core --features native-cpu --lib boot::tests::sp_clocks`.
Compare both banks with warmed instruction lines for the load tests.
Keep the prefill loop off the tested instruction-cache indices. Check
the 128-opcode fetch difference, dependent and spaced load differences,
an event before dependent use, a DMA beat between reads and a load
while the RSP runs. Rerun the cold IPL3 stops below when changing local
memory timing.

For CPU reads of SP_STATUS, SP_DMA_BUSY, DMEM and IMEM, run
`cargo test --locked -p pinch64-core --lib boot::tests::sp_read_phase`.
Use Count stamps with both opening halves and three RCP phases. Check
the common slow phase, including through paired and 32-load local
chains, against register-only controls. Change the Count origin. Check
SP_STATUS before and through use with the RSP stopped and running.
Run `boot::tests::sp_dmem_read` for a held load requested on a short
phase and granted on a long phase.

For SP_STATUS commands run
`cargo test --locked -p pinch64-core --lib -- sp_status_command timed_poll`
and `cargo test --locked -p pinch64-core --test cartridge_ipl3`.
The [warm CPU probes](../crates/pinch64-core/src/boot/tests/sp_status_command.rs)
separate the store and readback brackets using the RSB1 spacings,
no-store and no-load controls. They also cover the dependent RSD1
read, RPE1's early DMEM markers and its 28-NOP BREAK contrast with
and without interrupts. The six restore cuts and the read on the
first DMA beat check the inferred timing model. The cartridge case
checks the interrupt PC and exact ERET resumption after release.

For SP DMA start and row timing run
`cargo test --locked -p pinch64-core --lib boot::tests::sp_dma_timing`
and `cargo test --locked -p pinch64-core --test rcp sp_dma::`. Mirror the
console fixture's RSP program and observer where the model distinguishes
them, and prefer contrasts to absolute release-to-interrupt times.

For CPU stalls during SP DMA run
`cargo test --locked -p pinch64-core --lib reference::dma_stalls`.
The [stall tests](../crates/pinch64-core/src/reference/dma_stalls.rs)
compare against integer IR at every tick of a wait. Have the first beat
replace the instruction due on that tick, both at Compare and before it.
Check queued writes, retry, single-step halt, RI history, read timestamps
and a renderer write observed by the next beat. Exercise both active
and halted transfers. For a sustained comparison on both CPU engines,
use [the `dma-rows` guest](../tools/bench/README.md#compare-builds).

For SP_DMA_BUSY polling, stop and restore through the last queued
beat in both RSP clock phases. Check a read on that beat and one
just after it, both with a NOP slot and with the read in the slot
of a branch to itself. In the latter case check that the last slot
executes after the branch falls through. Change the branch after it
issues to distinguish its saved target from the next fetch. Replace
the delay slot by DMA on its issue tick, try single-step, and verify
the stores after the loop.

For a longer row, cut at a short beat interval and resume with the
remaining countdown. Check DMEM ownership, hidden halfwords and audio
frame observations through the cut. During a cached CPU wait compare
a NOP slot with a live counter increment. A counting slot is applied
once per completed slot: cut on both clock phases, at an event, at an
interrupt and around SP DMA and local RSP prefixes, and check 32-bit
and 64-bit wrap against stepped execution.

For the same DMA service during cached CPU waits run
`cargo test --locked -p pinch64-core --lib reference::active_idle_tests`.
Have a queued transfer patch the next RSP instruction as a cached flag
load retires. Check fault retry after restore, the pending load stall,
interrupt entry and the last beat against stepped execution. Compare
[`dma-idle` and `dma-rows`](../tools/bench/README.md#compare-builds)
to separate idle-loop work from the cost of stalled transfers.

For DPC word reads run
`cargo test --locked -p pinch64-core --lib dpc_reads` and
`cargo test --locked -p pinch64-core --test rcp -- dpc_counters:: dp_registers::`.
Compare the [dependent CURRENT and register-copy windows](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/rdp-commands.md#L3036-L3062)
with both instruction lines warm. Vary the entry phase and check the
shorter dependent OR window separately. Across a mid-stall restore,
verify that the first CLOCK value survives and the next read samples
later guest time. A polling loop can overshoot a Count target by
up to one iteration. Compare its actual sample times when investigating
the CPU-to-RDP ratio in nemu64-test.

For instruction fetch timing run
`cargo test --locked -p pinch64-core --lib -- demand instruction_index_invalidate explicit_instruction_cache_fill`.
Check both opening Count phases and all eight target words against
the [warm and cold call windows](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cpu.md#L440-L477).
Keep the return delay slot resident even when it crosses a line.
Check a sequential miss with an owed branch slot across restore and
compare 511-index sweeps including and excluding the executing line.
Keep explicit Fill I as a separate slope control.

For clean data refills run
`cargo test --locked -p pinch64-core --features native-cpu --lib -- refill native_stores_displace`.
Compare the warm and cold 128-line totals against the [console bounds](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/access-state-data.json#L368-L533).
Vary instruction placement, line order, clean victims and first use.
For SW, SD, SWC1 and SDC1, check every written lane and the rest of
each allocated line, including unchanged RDRAM before writeback.
Compare [isolated SB followed by a hot LW](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L367-L377)
with and without a gap. Exercise a restore between allocation and
a load of a different line on the same page.
Check bank independence, competing transfers, a long-gap continuation
from bytes and refusal before retirement. The isolated Load Miss
cases in nemu64-test separately exercise 8 KiB conflicts with VI on
and off. The nominal model does not qualify refresh-induced tails.

For the [IRB1 spill comparison](https://github.com/rcombs/Accu64/blob/6a09a8d557ec492ae14854cdc2965377d8167a75/docs/qualification/cpu.md#L2339-L2369),
pair each arm with its own resident control. Sweep both Count half
phases and all three CPU positions relative to the RCP. Change only
the first word offset and the number of NOPs on a taken backedge.
Check the first-only miss saving and offset against the console bands.
Move the spill one instruction later as a model control. This must
remove the extra cost on a first miss and have no effect on a last
miss. For the last-only register-minus-spill contrast, sum two runs
three CPU clocks apart. That retains the same RCP phase and cancels
half-Count rounding. Compare this sum in CPU clocks with twice the
console band. Individual unpaired samples can still fall below the
matched console band. Keep that bound open.
Exercise a delay slot, a cut inside the stall, byte restore and a
native exit into a cold line.

The same filter covers dirty refills. Compare both directions of the
[bank placement test](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L5-L28)
at one, eight and 64 lines. Verify the A/B comparison with only the
victim bank changed. Check the third-page load at 26 and 34 Count
issue separations, the old and new pages after a long gap, and restore
during service with a newer marker in backing RAM. Run the `remapped_victim`
filter too for the fallback path.

For indexed writeback admission run
`cargo test --locked -p pinch64-core --lib -- index_writeback`.
Compare matching Count phases of the [trailing dirty populations](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/cache-writeback.md#L150-L168)
with a clean sixteen-index control, keeping the final CACHE at the
same address. Check the separate 512-index loop with leading and
spaced dirty lines. Stop before and at the next issue, restore in the
middle of a burst and verify that a completed write is never repeated.

For uncached words run
`cargo test --locked -p pinch64-core --features native-cpu --lib -- refill store_buffer`.
Hold an uncached word address fixed and prime the same page, the
preceding page or another bank before a register-only delay. Compare
the dependent Count bracket with the [uncached dwell probe](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/memory.md#L1096-L1109).
Also check a cached successor, an event and restore inside a page
change, and a word read after a store slot frees but service continues.

For VI effects run
`cargo test --locked -p pinch64-core --features native-cpu --lib -- vi_reads cached_poll rsp_texture_sync_bounds`.
Compare the [closed horizontal window](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1068-L1110)
with passing and empty vertical windows in both banks. Check the first
and next dependent word separately. Cross a bank during a line, stop
on either side of the request, and restore after an RDP submission on
the same tick. Compare cached polls and generated arithmetic and store
loops with ordinary execution across requests. Have the RSP schedule a
texture completion before, on and after a VI read. Check that cached work
stops before completion even when the read comes first and the next line
is still distant. Run both cached and uncached VI timing groups in
nemu64-test. The measured [paced bursts](https://github.com/rcombs/Accu64/blob/46be29ebff7302fd9340c6bc638d8d1d7a02b406/docs/qualification/memory.md#L1250-L1283)
remain an independent limit on claims of contention accuracy.

For the data cache busy interlock run
`cargo test --locked -p pinch64-core --features native-cpu --lib -- store_busy native_slot_store native_adjacent_store native_halfword_copy native_indexed_stream`.
Keep one NOP between operations in the spaced control and the same
instruction count in the adjacent arm. Check successful and failed
conditional stores, the branch target, a stop between allocation
and the next access, and the last generated iteration at both exits.

M3-02 can start a bounded real-native experiment on qualified semantics while
these checks advance. Host pacing in M4-04 consumes the declared guest-time
contract; faster host execution or a chosen presentation rate cannot qualify
1× guest speed or repair incorrect guest timing. Final release claims still
require the applicable timing and host evidence.

## Cold cartridge boot diagnostic

Run the repository's redistributable libdragon IPL3 through the reference core
and stop after it requests the SP DMA IMEM clear.

```sh
cargo run --locked -p pinch64-headless -- cartridge boot \
  crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64 \
  --instruction-budget 4000 --stop-at 0xFFFFFFFFA40003D4 --format json
```

The command starts at the authenticated IPL2 handoff (CIC 6102/7101 for this fixture). It
reports the normalized cartridge SHA-256, stop reason, final virtual PC,
retirement count and machine digest. For this fixture the requested stop
is reached after 2,413 guest instructions in each of the three supported
dump byte orders. The earlier stop at `0xFFFFFFFFA40003B0` still reaches
the first busy poll after 2,404. The authored `sp_dma` guest tests separately
qualify transfer completion and pending-state replay. With `--stop-at`, a
successful run reaches the requested
PC within the budget. With the PC omitted, using the full budget is a
successful bounded run. An unsupported access, another execution fault
or an IPL3 authentication error exits with status 1. The command records
the execution prefix for the supplied image and budget. Gameplay
qualification uses separate full-machine evidence.

With `--format json`, a failure before execution uses the same
`pinch64-cartridge-startup` version 1 result as
[cartridge run](#headless-cartridge-field-runs), with outcome `error`
and zero requests attempted. Check the stage before retrying. A cartridge
or SD file read failure gives `read_image`, cartridge rejection or board
setup failure gives `boot`, and refusing an existing SD destination gives
`output_paths`. Local details stay on stderr. Argument errors, a guest
stop and a failed SD export after execution are outside this startup report.

`--expansion-pak` installs the 8 MiB Expansion Pak on the cold launch.
`--is-viewer` attaches an IS-Viewer 64 board to the cold launch and
reports the guest's text after the summary (`is_viewer` in JSON). With
`--until-output TEXT` the command runs in slices of at most 1,000,000
instructions, and exits 0 only when the captured text contains `TEXT`
before the budget or another stop. Both boot and field runs can match a
marker across reads, but never across bytes the board dropped. The reported
text concatenates the retained bytes, so use `output_found` for the marker
result when `dropped` is nonzero. The board itself is covered by the
`cartridge_is_viewer` tests.

```sh
cargo run --locked --release -p pinch64-headless -- cartridge boot ROM.z64 \
  --instruction-budget 4000000000 --is-viewer --until-output "Finished in"
```

`--symbols ELF` names the final PC, and after a delivered exception the
exception PC, from a local big-endian MIPS ELF32 such as a libdragon
build's `build/*.elf`. The report (`symbols` in JSON) gives each address
with its symbol, offset and status. `verified` means the whole symbol's
loaded bytes in the ELF equal guest RDRAM at the same KSEG0 or KSEG1
address, read without a CPU access. Other statuses say why a name is not
trusted: `memory_differs`, `mapped_address` (a TLB-mapped symbol, not
checked), `not_loaded`, `outside_ram`, `no_symbol` and `outside_elf32`.
An unreadable or malformed file is reported as `rejected` with its reason.
The file never changes execution, the exit status or the state digest.
A `verified` name applies to the bytes present at the stop.
`symbols.code` compares every KSEG0 and KSEG1 function symbol the same way
at the stop and gives the counts (`verified`, `memory_differs`,
`not_loaded`, `outside_ram`) and the lowest-addressed function that
differs. All verified means the ELF is the build in RDRAM. A difference
points at a stale ELF, an overlay loaded over that address, or code the
guest changed. It is a check at the stop, not a record of when the bytes
changed. For that, add `--code-record FILE` to `cartridge run`:
`symbols.fills` compares every recorded instruction-cache fill with the
bytes the ELF loads at the line's KSEG0 address and counts `matching`,
`differing` and `outside_elf` lines. `first_differs` gives the guest
`ticks` of the earliest differing fill and names its first differing word,
with that word's status at the stop. The
[libdragon overlay fixture](../crates/pinch64-headless/tests/fixtures/libdragon-overlay/README.md)
loads code over a function it already ran, and the report names the
second fill of that function at the time it first ran.
The [libdragon crash fixture](../crates/pinch64-headless/tests/fixtures/libdragon-crash/README.md)
is a pinned example. libdragon's own handler, reached in a field run,
independently names the same function:

```sh
cargo run --locked --release -p pinch64-headless -- cartridge boot crash.z64 \
  --instruction-budget 4000000 --symbols crash.elf
```

`cartridge boot --trace-budget N` records up to N retired instruction PCs
(`trace` in JSON, `Trace RETIRED PC` lines in text), each with the number
of instructions retired before it. `--trace-from-retired R` starts the
trace after R instructions, so a rerun with R a few instructions below an
untraced run's `retired` shows the instructions that led to its stop.
Guest time is deterministic, so the rerun reaches the same stop. With
`--symbols`, each PC is named and checked as above at the stop. Tracing
steps one instruction at a time and needs `--engine reference`; it leaves
the PC, retired count, stop and state digest unchanged. With
`--until-output`, output is still checked at the untraced run's slice
boundaries, so the traced run stops where the untraced one did. On the crash
fixture, the last two traced instructions are the call at `main+0x2c` and
its delay slot, the caller frame libdragon's own backtrace reports.

`cartridge run --symbols ELF` does the same for a field run, where the
guest's own handler runs. It names the final PC and the first exception
the guest took (`symbols.first_exception` with its request index),
checked against RDRAM at the end of that request. Watching for that
exception changes no field result, digest or exit status.

`--sd-card FILE` attaches a SummerCart64 board with that raw disk image in
its SD slot. The file is only read. The report gives the number of sectors
whose final bytes differ from the mounted image and the SHA-256 of the
resulting image (`sd_card` in JSON). `--sd-card-out NEW` writes that image
to a file that must not exist yet. Boot refuses an existing destination
before running, including a dangling symbolic link or the input itself.
Both `cartridge boot` and `cartridge run` attempt the export even after
an unsupported stop that can leave the guest's filesystem half updated.
When you request an export, check `sd_card.written` for its outcome.
If creation, writing or syncing fails after execution, the command exits
with status 1, reports the local error on stderr and tries to remove any
partial file it created. The guest report still includes the sector count
and digest of the resulting in-memory image. Without `--sd-card-out`,
the report omits `written`.
`sd_card.usb` reports what the guest sent through the board's USB port to
the virtual host: the packet count, the count of packets that are not text
(datatype 1), packets dropped once about 1 MiB was pending undrained (every
later packet until the next drain), and the
text packets' bytes in order. The text report prints that text between
`--- SC64 USB text ---` and `--- end SC64 USB text ---`.
The board is covered by the `cartridge_sc64` core tests, the headless
`cli` test and the [libdragon USB log fixture](../crates/pinch64-headless/tests/fixtures/libdragon-sc64-usb/README.md).
A libdragon program using `debug_init_sdfs("sd:/", -1)` can
read and write files on a FAT image this way, alone or after
`debug_init_isviewer()`, and `debug_init_usblog()` sends `debugf` text
over USB. `debug_init(DEBUG_FEATURE_ALL)` was seen to do both in a manual
run with a FAT16 image. ROM stores stop once
libcart has turned ROM write on;
see [Architecture](ARCHITECTURE.md#direct-cartridge-execution-test):

```sh
cargo run --locked --release -p pinch64-headless -- cartridge boot ROM.z64 \
  --instruction-budget 400000000 --is-viewer --sd-card card.img \
  --sd-card-out card-after.img --until-output "done"
```

`cartridge run` takes the same `--expansion-pak`, `--is-viewer`,
`--sd-card` and `--sd-card-out` launch hardware and reports `sd_card` the
same way. An input script that declares a start describes a console without
the board, so `--sd-card` refuses it; see
[Headless cartridge field runs](#headless-cartridge-field-runs).

`cartridge run --disk-drive IPL` takes a 4 MiB big-endian 64DD IPL in
place of a cartridge image and boots a console with the drive attached, no
disk and no cartridge. It refuses `--save`, `--save-out` and `--sd-card`;
movies record and replay it (see below). `--disk IMAGE` inserts an NDD, MAME or
D64 disk image (see [Architecture](ARCHITECTURE.md); the last two in
their NDD form),
which is only read; written blocks last for the run. Reports then add a
`disk` section with the written block count and the SHA-256 of the image
with the writes applied, and `--disk-out FILE` writes that image to a new
file whatever ended the run, as `--sd-card-out` does. Passing it as the
next run's `--disk` continues from what the guest wrote, unless the guest
rewrote the system area or disk ID blocks so that the image no longer
loads. `--disk-change N:none|FILE` takes the disk out before request
`N`, even mid-transfer, or inserts the NDD image FILE into the empty
drive; `N:none` then `N:FILE` swaps disks, and a disk of an image taken
out earlier in the run, from any file of that image, goes back in as the
same disk, with what the guest wrote to it. Each change is reported
(`disk_changes` in JSON: `request`, `change` (`eject` or `insert`),
`sha256` of the disk inserted or taken out with its writes,
`written_blocks` for an ejected disk, counted over the whole run, and
`outcome`); a refused change
(`empty` or `occupied`) or one not made by the end fails the
run. The `disk` section and `--disk-out` then
describe the disk in the drive at the end: `inserted` is false, and
`--disk-out` fails the run, when the drive ends empty. Reports name the disk's SHA-256 where
they name an image, or the IPL's without a disk: the disk inserted at boot,
whatever changes follow. The core `disk_drive`
tests (with a synthetic disk), the `disk_image` and drive unit tests and
the 64DD handoff unit test cover the drive with authored programs; retail
IPLs and disks are private inputs. `--disk-drive-ipl IPL` instead attaches
the drive beside the cartridge IMAGE, which boots as usual and keeps its
save options; `--disk` then goes into that drive. It refuses
`--disk-drive`, and reports name the cartridge. Disk titles need the Expansion Pak:

```sh
cargo run --locked --release -p pinch64-headless --features rdp -- cartridge run \
  --disk-drive IPL.n64 --disk GAME.ndd --expansion-pak --render --fields 1500 --scanout disk.ppm
```

The native test `production_ipl3_loads_and_executes_a_big_endian_mips_elf`
uses the pinned production IPL3 with an authored single-segment ELF.
The ELF entry differs from both the cartridge header entry and the start
of the segment. The test checks the loaded bytes and the guest's executed
RAM store.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_loads_and_executes_a_big_endian_mips_elf
```

The native test `production_ipl3_guest_uses_the_destination_audio_clock`
boots the same authored ELF from NTSC and PAL destination headers. The guest
queues two PCM frames. The test checks each region's first two nominal DAC
boundaries, the PCM data and replay from the pending buffer.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_guest_uses_the_destination_audio_clock
```

`production_ipl3_replays_pcm_generated_by_the_rsp_and_consumed_by_ai`
also starts from the production IPL3. Its guest loads authored microcode
into IMEM via SP DMA. The microcode creates both stereo frames in DMEM
and sends them back to RDRAM through SP DMA. The CPU queues the result
through AI. The test verifies the RAM transfer, the NTSC DAC boundaries
at 124 and 247 guest ticks, and fresh-machine replay from
snapshots taken after releasing the RSP and after queuing AI.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_replays_pcm_generated_by_the_rsp_and_consumed_by_ai
```

The SRAM cold-restart cases boot an authored compatibility payload with
the declared 32-KiB board, 96-KiB banked board, or 128-KiB contiguous
board. The guest reads and fills blank SRAM through PI. The banked case
uses the third window at `0x08080000`. The contiguous case uses
`0x08010000`. Both addresses map to raw byte offset 65,536 in the
respective save. A fresh authenticated machine imports the caller's
committed bytes and reads the record through the same DMA path without
repeating the write.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  authentic_cartridge_guest_reads_committed_sram_after_cold_restart
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  authentic_cartridge_guest_reads_third_sram_bank_after_cold_restart
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  authentic_cartridge_guest_reads_contiguous_sram_after_cold_restart
```

The native test `production_ipl3_guest_reads_programmed_flashram_after_cold_restart`
boots the production IPL3 with an authored ELF that programs the declared
byte-addressed FlashRAM. The guest observes busy and completion status and
programs only the selected record bytes. A fresh authenticated launch
imports the caller's committed contents, recovers the record through PI and
skips programming.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_guest_reads_programmed_flashram_after_cold_restart
```

The native tests for EEPROM cold restart boot the production IPL3 with
an authored ELF for each declared capacity, 4 Kibit and 16 Kibit. The
guest reads and programs the final block through SI/Joybus, checks the
device ID and polls EEPROM status to completion. A fresh authenticated
launch imports the caller's committed bytes, reads the record through SI
and skips programming.

```sh
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_guest_reads_programmed_eeprom_after_cold_restart
cargo test --locked -p pinch64-core --test cartridge_ipl3 \
  production_ipl3_guest_reads_programmed_16_kibit_eeprom_after_cold_restart
```

## Headless cartridge field runs

`pinch64 cartridge run` boots an image normally through the host
`CartridgeSession` that the desktop adapter uses, with a blank save board
unless `--save` supplies its contents.
It then makes a declared number of VI field requests. By default controller 1
is connected with no buttons held and ports 2–4 are empty. `--input SCRIPT`
replays a per-field controller script for ports 1–4 instead. JSON `input`
names which applies; headless never reads host controllers. The format is the
desktop's `--input` format ([desktop README](../crates/pinch64-desktop/README.md#automation)),
parsed by the shared `pinch64_host::script`. Field `N` of the script is request
`N`, counted from 0. A run refuses a script whose `program` line names another
cartridge or whose `start` line is not `start boot` with this run's `--save`
contents and per-port Pak identities. A cartridge clock starts at 2000-01-01 00:00:00 in
guest time; a script's `clock` part replaces it before the first request. A
`start boot` line without one is refused for a cartridge with a clock, and one
with a clock for a cartridge without. It also refuses one that ends before the last
request. A legacy `start boot` selects 4 MiB. For an 8 MiB recording,
use `--expansion-pak` on both the SDL recording and the headless replay.
Its start line begins with `start boot expansion-pak`. For buffered EEPROM,
use `--buffered-eeprom` on both runs. Its `buffered-eeprom` marker follows
`boot` or `expansion-pak` and precedes the save identity. Without that marker a
boot declaration requires timed writes. A hardware mismatch in either
direction refuses replay before the first request. A declared start
still excludes `--is-viewer`, `--sd-card`, `--disk-drive-ipl`, `--bio-sensor` and `--snap-station`. Scripts without a start line use the requested
launch hardware.

For a recording with controller accessories, supply the same starting media.
Use `--controller-pak FILE` or `--rumble-pak` on port 1 and repeat
`--port-controller-pak PORT=FILE` or `--port-rumble-pak PORT` for ports 2–4.
Each port accepts one Pak. Omitted slots are empty. Mounting a Pak leaves
the script's pad connections unchanged. For a Transfer Pak start, supply
`--transfer-pak PORT=GB_ROM` with the same Game Boy ROM and, when the start
names a `gbsave`, `--game-boy-save PORT=FILE` with the same save file.
A Controller Pak input must already exist and contain exactly 32 KiB of raw
card data. Keep a copy from **before** the recording. The desktop may have
updated its working card since then. Headless runs use independent in-memory
copies and refuse outputs that alias the inputs.

For example, replay a recording made with a card on port 1 and rumble on port 3.

```sh
pinch64 cartridge run --fields 180 --input play.script --controller-pak start.pak \
  --port-rumble-pak 3 --format json IMAGE.z64
```

With any Pak mounted, JSON includes `paks` in port order 1–4. An empty
slot is `null`. A `controller` entry reports `initial_sha256`, `final_sha256`
and `changed` for the entire card. A `rumble` entry reports the guest's
final `motor_on` bit and, sampled after every request, `on_requests` (how
many ended with the motor on) and the first and last such request, counted
from 1 (`first_on` and `last_on`, `null` if none). A pulse that starts and
stops within one request is not seen, and none of this establishes physical
vibration. Both entries identify their type in `kind`.

To swap Paks during a run, add `--pak-change N:PORT=none|rumble|FILE`
once per step. The change applies before request `N`, counted from 0 like
script fields: `none` removes the Pak, `rumble` inserts a Rumble Pak and
`FILE` inserts a copy of an existing 32 KiB card. Inserting needs an empty
slot, so a swap is a removal and a later insertion, a few requests apart
so the guest sees the empty slot. `N` must be less than `--fields`, and a
card file named `none` or `rumble` is written `./none` or `./rumble`. A
port takes at most one change per request, so one port cannot name the same
`N` twice. While the guest has serial work in flight, a change waits for the
next request and the port's later changes move back by the same delay, so
the spacing holds. JSON lists each change that was made, refused or skipped
in `pak_changes` with its `planned` and actual `request`, `port`,
`change`, `outcome` and the `inserted_sha256` or `removed_sha256` of a card.
After a refusal the port's later changes are listed as skipped. A refused
change, or one not made by the end (also when a halt or `--until-*` stops
the run first), fails the run. `paks` then reports what each slot holds at
the end. For a card, `initial_sha256` is the first card the port held, so
after a swap to another card `changed` compares two cards; the per-change
digests are exact. A `rumble` entry's request log covers every Rumble Pak
that port held. A changed port cannot also use `--pak-out`.

To use a Voice Recognition Unit, add `--voice-unit PORT` (2–4; games that
need one expect 4). That port then takes no controller: a script that gives
it input fails the run at that request. Add `--say N=WORD` or `--say N=none`
once per utterance, in request order. It applies before request `N`, or
before the first later request at which the unit is listening and the
dictionary holds that word, and after the game has read the previous
utterance. It says the dictionary word with that index, counted from 0 in
the order the game loaded it, or speech that matches no word. The unit
listens from its init, which can come before the game loads its words, and a
game may read voice input only while the player holds a talk button, so
script that input around the utterance. JSON `voice_unit` gives the `port`,
the `dictionary` the game loaded (each word as hex bytes, which can identify
the game, so keep reports from retail runs private), each word's readable
`names` (the kana of a word in the Japanese unit's Shift JIS form, `null`
for other words such as the English unit's phonetic codes), whether the unit is
still `listening`, and each utterance with its `planned` and actual
`request`, `word` and `outcome`: `answered` once the game read it,
`discarded` when the game restarted, stopped or reset recognition first, or
`said` while unread. Any outcome but `answered`, or an utterance not said by
the end, fails the run. `--movie-out` records the unit and each utterance
at the request it was said before, and `--movie` says them again, so the unit
options exclude `--movie`. Traces do not record the unit, so they also
exclude `--verify-trace`.

To use an N64 Mouse, add `--mouse PORT` (1–4). That port takes no
controller and no Pak. The input script's entry for that port drives the
mouse instead: A and B are the left and right buttons, and the stick values
are the motion added before each request while the entry holds, positive to
the right and upward. A game's read returns the motion since its previous
read, so with `--controller-polls` a request's first read shows its motion
and later reads show none. JSON `mouse` gives the `port`. A `--movie-out`
movie names the mouse's port in a `mouse` line, and its script holds the
mouse's input; `--movie` plugs the mouse in there, so `--mouse` excludes
`--movie`. Traces do not record the mouse, and poll input expects
controllers only, so `--mouse` also excludes `--verify-trace` and
`--poll-input`.

To put a Bio Sensor in a Pak slot, add `--bio-sensor PORT=BPM` (port 1–4,
repeatable). Its synthetic pulse beats BPM times a minute of guest time
from power-on (0 never beats); see
[Bio Sensor](ARCHITECTURE.md#bio-sensor). JSON `paks` reports
`{"kind": "bio_sensor", "beats_per_minute": BPM}` for the port. A port takes
one Pak. A `--movie-out` movie names each sensor and its rate in a
`bio-sensor` line, and `--movie` fits them, refusing a Pak option for their
ports; traces do not record the sensor, so `--bio-sensor` excludes
`--movie` and `--verify-trace`. A
declared start in an `--input` script describes a console without the
sensor, so such a script refuses `--bio-sensor`; a movie names its sensors
in `bio-sensor` lines instead.

To put a Transfer Pak in a Pak slot, add `--transfer-pak PORT=GB_ROM` (port
1–4, repeatable) with a Game Boy or Game Boy Color ROM. A cartridge's RAM
starts at zero and an MBC3 timer at day 0. `--game-boy-save PORT=FILE` starts
it from a copy of a save instead: the RAM, then for a timer the 48-byte clock
footer that BGB and SameBoy write. The input is never written.
`--game-boy-save-out PORT=FILE` writes the final save in the same layout to a
new file, with the clock as guest time left it and the time of writing.
For a cartridge, JSON `paks` reports `{"kind": "transfer_pak", "rom_sha256": …,
"initial_ram_sha256": …, "final_ram_sha256": …, "changed": …}` and, with an
output, `"written"`. The RAM digests leave out the clock; a cartridge
without RAM has neither digest, and `changed` is then false. A cartridge
that keeps neither RAM nor a timer refuses `--game-boy-save-out`. A declared
start, and so a movie, names the Pak in the port's place (after `port P` for
ports 2–4) as `transfer ROM_SHA256`, followed by `gbsave SAVE_SHA256` when
`--game-boy-save` gave a file; a replay must supply the same files. The save
file's bytes are its identity, so keep a copy from before the recording: a
file rewritten since, even with only a new write time in its clock footer,
no longer matches. When the start names no `gbsave`, omit `--game-boy-save`,
even if the desktop has since created the file. A Transfer Pak stays in its
slot, so `--pak-change` cannot name its port.

`--transfer-pak PORT=none` inserts a Transfer Pak with no cartridge (give a
ROM file named `none` as `./none`). JSON `paks` reports it as
`{"kind": "transfer_pak", "changed": false}`, with no `rom_sha256`. It takes
no save. A start can name a Pak only by its cartridge, so an empty Pak
refuses `--movie`, `--movie-out` and scripts that declare a start;
`--verify-trace` checks it through the machine state.

To run a game as at a Pokémon Snap Station kiosk, add `--snap-station`. It
plugs the station's link into port 4, so the input script cannot name that
port, and port 4 answers as a controller at rest. When the game asks the
station to reset the console, the run cold boots before the next request,
keeping the station and the cartridge save; see
[Snap Station](ARCHITECTURE.md#snap-station). With `--render`,
`--snap-station-out DIR` writes each photo the game shows the station to an
existing directory as `photo-NN.ppm`, from the field that ends a quarter
second after the game shows it. JSON `paks` reports the station's step and
photo count, and `snap_station` reports `photos_shown`, the photos captured
and missed (null without `--render`), the requests before which the console
was reset, and `reset_due` when the game asked for a reset in the last
request. The directory must exist when the run starts.
`--snap-station` excludes movies, traces, `--poll-input`, a declared start
and another Pak on port 4. A reset replaces the machine, so it also
excludes the diagnostics kept in it or counted from its start:
`--ai-activity`, `--code-record`, `--code-stores`, `--code-replay`,
`--cpu-interval`, `--require-native-retirement`, `--rsp-block-stats`,
`--require-rsp-segment`, `--rsp-spans-out` and `--rsp-prepare`. Native CPU
execution totals and `eeprom_activity` cover the time since the last
reset.

To carry a Controller Pak into another cold boot, use `--pak-out PORT=FILE`
once per card you want to keep. For example, write on port 1 and reopen
that card on port 3 with a matching second script.

```sh
pinch64 cartridge run --fields 215 --input write.script --controller-pak start.pak \
  --pak-out 1=updated.pak --format json IMAGE.z64
pinch64 cartridge run --fields 145 --input read.script --port-controller-pak 3=updated.pak \
  --format json IMAGE.z64
```

Each requested port (1–4) needs a mounted Controller Pak. Disconnecting
a pad in a script leaves its card mounted. The export includes exactly
the 32 KiB covered by `final_sha256`, even for an unchanged card or a run
that halted. It does not wait for unfinished guest operations. Check both
run completion and the card's `written` flag before using it. Other cards
omit this flag.

Choose new names in an isolated directory. The player's staged file creation protects existing files from replacement.
Exports are independent. If one fails, others may still succeed. After a
directory sync error the new file may exist with unconfirmed durability.
Keep the original and use a fresh destination to retry.

```sh
cargo run --locked -p pinch64-headless --features rdp -- cartridge run \
  --fields 3 --render --memory 0x100000:307200 --scanout field.ppm \
  --format json IMAGE.z64
```

For each request it reports `field`, `no_field` (a blank VI reached the
session's field budget) or `halted`, and the machine's guest time in ticks.
With `--render`, paraLLEl-RDP renders guest RDP work on the first usable
Vulkan device. The host can reuse identical progressive pixels for
[synchronous readback](../crates/pinch64-host/src/render/readback.rs).
The report names the device and gives each field's scanout size and the
SHA-256 of its row-major RGB8 pixels (`rgb_sha256`). Its `capture_stage` is
`renderer_scanout`: the renderer's VI output at the field start that ended
that request, not scaled by the host. A `no_field` or `halted` request has
a `null` scanout. Guest RDRAM bytes, such as the framebuffer, are hashed by
`vi_memory` (per field, at `VI_ORIGIN`) and `memory[]` (after the last
request), not by `scanout`. New stage values may be added; do not compare
digests across stages or across reports that encode pixels differently.
`--scanout` writes
the last scanned-out field as a binary PPM
whose pixel bytes are exactly those digest bytes. Use a writable directory
and a writable destination if it exists. A failed write before replacement
keeps the previous capture. Replacement follows an existing symlink and
leaves other hard links on the prior frame. On Unix, new captures use mode
0600 subject to umask. Replacement copies ordinary permission bits but
does not guarantee ownership or ACL preservation. A directory sync error
fails the command even if the new frame is already visible.

A game that sets VI gamma dither (`VI_CTRL` bit 2) gets different noise
at every scanout, so a still picture never has the same `rgb_sha256`
twice. Add `--no-vi-gamma-dither` (with `--render`) to compare such
pictures by digest. The renderer then scans out every field as if the
game left that bit clear: equal sources give equal pixels, and a game
without the bit scans out as before. This is display policy. The guest's
VI registers, memory, ticks and state digest, the `vi_memory` probe and
the renderer's continuation are those of a run without the option, and
only `rgb_sha256`, the pictures and what is derived from them (`picture`,
`shots[]` signatures, a route's distances) differ. That holds for the
same input. A route takes its input from pictures: if a `wait` matches at
another request with the option, the input and the guest differ from
there, so compare the two runs' actions before relying on it. The JSON
report then has top-level `"vi_gamma_dither": false`. Without the option
the member is
absent and the report is unchanged. A state file does not hold the choice:
one written with the option loads without it and the other way round, and
a run that goes on without it draws the noise an uninterrupted run would.
A movie keeps each field's digest and no record of the option, so
`--movie` and `--movie-out` exclude it. A trace has the same digests:
verify one with the choice it was recorded with. The pictures are not
what hardware shows, so use the option to measure and not as accuracy
evidence.

To look at more than the last field, add `--shots DIR --shot-fields SPEC`
with `--render`. `SPEC` is a comma list over request numbers, counted from
0 like script fields: `N`, `A..B` (from `A` up to but not `B`),
`A..B:STEP` (every `STEP` from `A`) and `every:STEP` (0, `STEP`, twice
`STEP` and so on). For example, `0,60..120:10,every:300`. Each selected
request that scans out a picture writes `DIR/field-NNNNNN.ppm`, where
`NNNNNN` is the request number: request 12 is `field-000012.ppm` and the
`fields[]` entry with `index` 13. The file is a binary PPM whose pixel
bytes are exactly that field's `rgb_sha256` bytes. A selected request that
the run does not perform, or that scans out no picture (`no_field`,
`halted` or a scanout without pixels), has no file and is not a failure.
`DIR` must exist when the run starts. Files are always new, with mode 0600
on Unix subject to umask. If one exists or cannot be written, the run
stops after that request and fails; use a new directory for each run.
No other output of the run may name a file in `DIR`, however the
directory is spelled: `--scanout`, `--save-out` and the Pak exports
replace their file, and a replaced picture would still be listed with
the signature of the one first written. That is refused before boot.
JSON `shots[]` lists each written picture's `request`, `file` name
(without the directory) and `signature`. Text prints `Shot request N FILE
SIGNATURE`.

A `signature` describes a picture in 32 columns by 24 rows of cells, so
that pictures can be compared without reading pixels. Cell `(i, j)` of a
`W` by `H` picture covers the pixels with `i*W/32 <= x < (i+1)*W/32` and
`j*H/24 <= y < (j+1)*H/24` in integer arithmetic, or the one pixel at the
start of a range that is empty. Its value is the mean, rounded down, of
those pixels' luma `(77*R + 150*G + 29*B) >> 8`. The text is `32x24:` and
two lowercase hexadecimal digits per cell, row by row from the top left.
The distance between two signatures is 100 times the mean absolute
difference of their cells, rounded up: 0 only for equal signatures, 25500
between black and white. The same pixels give the same signature on every
host, and the same scene at another scanout size gives the same or a close
one. The pixels come from the renderer, so compare signatures only between
runs on the same Vulkan device and paraLLEl-RDP revision.

`--picture-stats` (with `--render`) adds `picture` to each JSON field that
has such a picture: `luma`, the mean of its signature's cells rounded
down, and `delta`, the distance from the previous picture of the run
(`null` for the first). The text field line gains `picture luma L delta
D` after its scanout (`delta none` for the first). A delta of 0 means a
still screen at this resolution: a change smaller than a cell can leave
every cell's rounded mean as it was. A delta above 0 means other pixels.
Use it to find where a screen settles or starts to move, then look at the
shots there. It reads the scanout after the request and nothing of the
guest, so it changes no other part of the report.

`--memory PHYSICAL:LENGTH`
(repeatable) adds the SHA-256 of a guest physical range after the last
request. It reads RDRAM as the VI, RDP and DMA see it, so dirty CPU data-cache
lines are not included. The command also prints the machine state digest.
`--memory-out FILE` writes the bytes that the digest covers to a new file.
It needs exactly one `--memory`. JSON `memory_written` and the text line
`Memory file written` say whether it was written; a range that is not
observable guest memory writes no file and fails the run. Like the digest,
the file is written however the run ended, so check the exit status too. The file is
guest memory, so one from a private game is private.
[`derived_image.py`](../tools/bench/README.md#derive-an-image-from-guest-memory)
joins such dumps to a cartridge image.

`--code-record FILE` writes the run's observed code as JSON lines, ordered by
guest ticks: each `load` names a cartridge-to-RDRAM PI DMA (`cartridge`,
`dram`, `length`) and each `line` is an instruction-cache fill (`physical`
32-byte line and its `bytes`), once per distinct content (with `--code-stores`, once per distinct content, store attribution and cartridge origin, so the same bytes can appear more than once and the replay checks each such entry). Addresses use the
same `0x` hex as `memory[]`; bytes are lowercase hex. The command refuses an
existing file before the first request. Uncached KSEG1 fetches and lines
already cached when recording starts are not listed. `dropped` counts
entries past the core's limit of 2^20 per list; the file then misses them
and stderr says so. The file can hold game code, so keep it private; on
Unix it is created with mode 0600 subject to umask, and a failed write
removes it. [`code_origin.py`](../tools/bench/README.md#classify-where-fetched-code-came-from)
classifies its lines against the image. Add `--code-stores` to also track CPU
stores from boot. Each `line` then has `stores`, eight entries, one per word.
When tracked CPU stores cover all four bytes and the fetched word matches
them, the entry gives the PC (low 32 bits, `0x` hex) of the last such store.
Otherwise it is `null`. Each `line` also has `rom`, eight entries: the
cartridge address (`0x` hex) that the word was copied from when all four
bytes still hold what a PI ROM copy of consecutive addresses wrote there and
the image holds those bytes, otherwise `null`. A CPU store clears it, even
of the same value. A restore keeps earlier records but requires new CPU
stores to all four bytes before a later fill can name a writer, even if the
restored bytes match. For gaps in coverage see the
[core notes](../crates/pinch64-core/src/code_record.rs) (addresses past
RDRAM, chip aliases, MI Repeat). A later write of identical bytes can
leave an older attribution. The run stays on the stepped CPU path, so it is
slower, and native retirement cannot be required with it.
The record then also has `read` entries: per CPU load PC (`pc`), merged
cartridge extents (`cartridge`, `length`) of ROM bytes that loads read back
from RDRAM after a PI copy, with the `ticks` of the earliest read in each.
Extents of one PC merge when at most 64 unread bytes separate them, because
a decoder often reads one stream from several PCs in turn.
A byte counts only while it still holds the image byte the PI copied there
and no CPU store has written it since; the
[core notes](../crates/pinch64-core/src/code_record.rs) list the limits.
`code_origin.py` then also counts the CPU-written lines, ranks the
producer store PCs and links producer routines to the cartridge bytes read
near them.
Add `--code-replay START:END` (hex virtual PCs, END exclusive) to capture
execution in that range and, after the run, replay it on a bare machine that
starts from the range's fetched code. Replay supplies PI ROM buffers from
the image and takes bytes past the image end from the capture. The [replay
notes](../crates/pinch64-core/src/code_replay.rs) give the rules and
premises. The summary's `code_replay` reports `segments`, `captured_steps`
and `replayed_steps`, the `external_bytes` (once per segment) and
`external_addresses` supplied at segment entry, `rom_bytes` copied from
the image and `past_image_bytes` supplied with their PI copy. These
counts describe the inputs replay used. They can exceed the minimum.
A stale cached load can require an external byte in place of a PI
byte. Replay may supply that address again on reentry, even if a PI
transfer during the earlier segment already restored the value.
Only the first load of a byte in a segment can supply its entry value.
A later incompatible cached alias can show as a mismatch.

The summary also reports
`sp_words` (SP memory words that loads in the range read, given once per
segment as the capture saw them),
`register_mismatches`, `call_register_inputs` (caller-saved values taken
after calls), `exception_exits` (segments that ended in an exception; the
replay must stop where the CPU took it), `exit_mismatches`, and
`words_checked` and `words_matched`: fetched words attributed to stores
inside the range and how many the replay reproduced. Check a fill inside
a segment after the same number of producer instructions have retired.
A later store must neither supply a missing word nor erase an earlier
match. If replay stops early in a segment, its remaining in-segment
fills count as unmatched. The exit mismatch prevents replay export.

Replay applies PI ROM buffers in recorded order with instruction fills,
even when a copy and fill share a tick. Between segments, at entry and
after the last segment, check fills before any later segment's external
inputs. Inside a segment, apply each PI buffer after the same number
of completed producer instructions. A buffer that arrives on a CPU
store's tick follows the store. A buffer that arrives while the CPU
stalls precedes the next instruction. Replay uses these recorded inputs
without running the PI device or reproducing its timing.

For example, if PI replaces two words of a line the producer wrote,
the next fill loses replay credit for both words even if the values
are identical. A CPU store after that copy can earn credit again.
Moving the end of the range across the fill must preserve the result.
A full-line copy can still verify the version against the image.

All four bytes must agree with both the last replay CPU stores and replay
RAM. The values can differ if code enables caching. Several stores can
assemble a word. For the last store touching any byte of the word, replay
must match both the low 32 bits of the PC and the instruction's position
in the captured producer. A delay slot counts as its own instruction.
Placed code, PI buffers and external bytes clear store evidence for the
bytes they supply.
Only inputs applied before the check affect it.

For example, excluding the helper that ran LL can make replay retire SC
without writing. An earlier SW of the same value leaves the bytes correct
but the writer wrong. A later SW after an instruction-cache fill cannot
fix that fill either. Even two visits to the same SW can differ. If a
failed SC redirects the second SW elsewhere, the first SW still leaves
the expected PC and bytes. That earlier visit cannot verify the word.
Compare with a capture that includes LL.

A restore ends the current segment. Replay checks earlier fills on their
own path, even if guest ticks repeat. It starts again with a fresh machine.
Earlier stores and reservations cannot establish a match for a newly
recorded word. Even an exact round trip may therefore reduce coverage.
A pending load from SP memory counts once when it retires. The first
segment on the new path supplies its entry registers and any pending branch.

On each path replay places the first recorded fills overlapping the range,
then the first instruction retired at each PC. A cached or pending word
can retire without a new fill. Each segment also compares a digest of its
ordered retired PCs and instruction words. If data placed over code makes
replay run a different instruction, the segment counts toward
`exit_mismatches` even when the final PC and output agree.

The record still names one PC per word. Capture keeps the last store's
position separately for each checked word at a retained fill. It does
not identify each contributing byte's writer or change which fills are
distinct. The exported version file omits writer PCs and store positions.
Repeat the capture and replay to check an older result.
Replay continues past a mismatch with captured values, so require both
mismatch counts to be 0 and the step counts to agree. Any `dropped`
capture or record entries prevent replay, even after a record drain.
Replay checks only undrained fills since capture began. Restoring a
different cartridge cancels capture.
The range must be KSEG0 code that needs no FPU,
TLB or device other than SP memory byte, halfword and word loads, and the
capture must start before the range first runs. A segment that accesses an
SP register or stores to SP memory counts as an exit mismatch.
With `--code-stores`, add `--code-replay-out FILE` to write the fetched
line versions whose eight words are verified, if the record dropped nothing
and any `--code-replay` is clean (nothing dropped, no mismatch, every step
replayed). A version is verified by the replay (`verified_by` `replay`)
when the range wrote all eight words and the replay reproduced them, and
otherwise by the image (`image`) when every word has a `rom` address. The
file gives each version's physical line, SHA-256 of the line, how it was
verified, its lifetimes and the digests of the versions it replaced, with
the image digest and the replay's range (`null` without a replay), ordered
by first lifetime. A lifetime runs in guest ticks from a fill that changed
the line to this version until the next fill that changed it again, or has
no end when the run ended first or a restore intervened. A line that
returns to an earlier version starts another lifetime. The in-memory record
lists each such fill, and JSON reports their count as
`code_record.changes`. With a replay, `code_replay.out` keeps its earlier
counts: `listed_versions` that the replay verified and `partial_versions`
that it reproduced only in part. JSON `code_replay_out` counts the
`listed_versions`, of them `replay_versions` and `image_versions`, and the
distinct `partial_versions` that the replay reproduced only in part and the
image did not verify, which are left out. A line the range rewrites with
other code is listed once per version. The file holds no game bytes but
fingerprints the image, so keep it private; like `--code-record` it must be
a new file, created with mode 0600 on Unix. The verifier accepts files up
to 256 MiB. If the indented JSON would exceed that limit, the writer uses
compact JSON with the same entries. If that too would exceed the limit,
the run reports an export error without creating the file.

A later run with `--code-record` and `--code-verify FILE` checks its distinct
fetched line versions against the file. Its `code_verify` report includes
`status` (`accepted` or `rejected`), the file's `listed_versions` and
`listed_lines`, and the run's
`fetched_versions`, `verified` (listed, and every judged change of the line
to it replaced a version the file lists it replacing), `verified_by_bytes`
(verified versions with no judged change, so only their bytes were
checked), `outside_lifetime` (listed, but some change to it replaced
another version), `changed` (the line is listed, but not with these bytes,
such as contents before the range wrote it), `uncovered`, `changes_judged`
and `changes_unjudged` (changes to listed versions with and without an
earlier fill of the line since recording began or the last restore),
`reused_lines` (lines with more than one listed version fetched) and
`record_dropped`. It rejects the whole file, with a `reason` and exit
status 0, when it is absent, unreadable, too large or malformed, another
format or version, written for another image, has an invalid range, or
lists a malformed, duplicate or out-of-order version, or lifetimes of one
line that overlap. The check judges each change by the version it replaced;
guest times, which other input can shift, and the sequence and number of
changes are not compared, so lifetime times are informational. A cached
line can keep running after its bytes in RAM were replaced, so a lifetime
ends at the next fill, not at the store. A lifetime shows only that the
version was the line's last fill: a line cached under another virtual alias
or made valid without a fill is not seen. The check runs after the last
request and never changes execution; the [module
notes](../crates/pinch64-headless/src/run/code_metadata.rs) give the rules.
These results appear only in JSON output.

`--retire-record FILE` counts the CPU instructions that retired, from
request `--retire-from REQUEST` (default 0) to the end of the run. It
writes one JSON document, `pinch64-retire-record` version 2, to a new file:

- `instructions` has `[pc, word, count]` for each distinct pair of virtual
  PC (its low 32 bits) and instruction word, in order of PC and then word;
- `call_targets` has `[pc, word]` for each instruction that a call went to;
- `retired` is the sum of the counts and `idle_skipped` counts apart the
  instructions of idle laps that the machine passed without running them;
- `idle` has `[pc, count]` for each address at which the machine stood
  when it passed such laps, in order of PC. The address is one in the
  idle code, not that of each instruction passed, and the counts sum to
  `idle_skipped`. Version 1 had no `idle`;
- `cartridge_sha256`, `from_request` and `requests` (how many requests were
  counted) name the run.

All numbers are decimal. An instruction that faults does not retire. A call
is a `jal`, a `jalr` whose link register is not `zero`, or a taken `bltzal`,
`bgezal`, `bltzall` or `bgezall`. Its target is recorded when the next
instruction retires at the target address, so an interrupt between the two
does not lose it. A call whose target does not retire leaves that address
open: it becomes a call target if an instruction retires there later by any
path. That can only add targets, which only excludes more functions. A call
that retired before `--retire-from` is not recorded. A linking
branch to the word after its delay slot names that word. The
[core notes](../crates/pinch64-core/src/retire_record.rs) give the rules.
While the record is on, all code runs on the stepped CPU path, where every
retirement is counted in one place. The run is slower. Idle loops are still
passed at once, and RDP draw windows are not extended. The report, the
pictures and the state digest are those of the same run without the option.
The JSON report adds `retire_record` with `from_request`, `requests`,
`retired`, `idle_skipped`, the numbers of `instructions` and `call_targets`,
and `written`. The command refuses `--code-stores`, `--snap-station`,
`--require-native-retirement`, a `--retire-from` at or past the request
count, and one before the request where `--state` starts. A run that ends
before request `--retire-from` writes no file and fails. The file holds
guest code words, so keep one made from a private game private. Like
`--code-record` it must be a new file, is created with mode 0600 on Unix,
and is removed if the write fails.
[`map_share.py`](../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map)
scores a code map against it.

For a scripted gameplay objective with a known RAM witness, add
`--until-memory PHYSICAL:HEX`. For example, if the scenario's independently
specified counter occupies four big-endian bytes at physical `0xc00`, wait
for value 1 with:

```sh
pinch64 cartridge run --fields 600 --input play.script --save start.sav \
  --until-memory 0xc00:00000001 --format json IMAGE.z64
```

The address uses the same decimal or `0x` notation as `--memory`. `HEX` is
1–64 literal bytes in memory order, with no `0x` prefix. This bound keeps the
optional comparison and report small; it is not a guest-memory limit.
The comparison uses the same device-visible RDRAM view, without a guest
load or advancing time. It happens **after each request**, including a
`no_field` request, and can miss a transient marker between boundaries.
It does not stop at an exact instruction, qualify a game-produced frame,
or replace evidence that the selected marker represents meaningful progress.

The optional `memory_objective` JSON member reports the `physical` address,
`expected` and `actual` lowercase hex bytes (`actual: null` if unobservable), `matched`,
`after_request` (counted from 1) and `ticks`. Its `status` is `matched`,
`budget_exhausted`, `halted`, `unobservable` or `interrupted`. A failed checkpoint
with budget left retains the last sample as `interrupted`. Only `matched` can succeed,
subject to the existing output checks. A halt fails even if the bytes also
match. The `--fields` value is the maximum request budget; the report still
contains the actual requests performed. The command refuses simultaneous
`--until-output` and `--until-memory` rather than choosing an implicit AND/OR
condition. Input scripts must cover the full requested budget, as before.
Text mode prints the same object after `Memory objective`.

The authored SRAM counter regression exercises this through the production
command: erased SRAM counts to 0, a diagnostic export boots a second scripted
session, and that session counts to 1. The wrong-marker control exhausts its
budget and fails. Reproduce it without a renderer or private content:

```sh
cargo --config profile.test.opt-level=1 test --locked -p pinch64-headless \
  --test cartridge_run memory_
```

That proves the scoped guest progression and diagnostic cold chain. An
export does not establish the ordinary player's save durability; continue
to inspect `save.busy` and use the owning persistence workflow for that claim.

To locate the first request that differs from a desktop recording, add
`--replay-trace` to the matching headless replay. Use the same cartridge,
starting media, input script, renderer, Vulkan device and request count.
Headless stops at the first halt. If the desktop kept recording halted
requests, compare only through that first halt. For a 30-request
recording with no accessories and 4 MiB, for example:

```sh
pinch64 cartridge run --fields 30 --input play.script --render \
  --verify-trace desktop.trace --format json IMAGE.z64 > verify.json
```

`--verify-trace TRACE` reads the whole trace before boot and refuses one
that is not exactly requests 0 to `--fields - 1` in the trace format. After
each request it compares that request's row with the recorded one. It
stops at the first row that differs. JSON `verify_trace` (text lines
`Verify`) gives `result`, `requests` and `matched`. `complete` means every
request matched. `diverged` names the `request`, the differing `columns`
(`state`, `video`, `audio`) and both rows. `stopped` means the run ended
first, for example at a halt. Only `complete` succeeds. Changing one input
in the script makes the state column diverge at that request, as the
`a_recorded_trace_verifies_and_reports_the_first_changed_input` test in
`tests/cartridge_run.rs` checks. A recording made by `--replay-trace`
verifies the same way:

```sh
pinch64 cartridge run --fields 30 --input play.script --render --replay-trace \
  --format json IMAGE.z64 > replay.json
jq -r '.fields[].replay_trace' replay.json > replay.trace
```

Each requested trace row follows the [desktop trace format](../crates/pinch64-desktop/README.md#replay-and-restore-m1-05).
It contains the zero-based request number (one less than JSON `index`),
canonical state digest, new XRGB8888 scanout and guest PCM tokens. Both
tokens hash little-endian data. They differ in encoding from the ordinary
RGB8 and big-endian PCM digests. A dash means no new image or no samples
respectively. Check the regular outcome and audio completeness alongside
the trace, including on blank or halted requests. Text mode prefixes each
row with `Trace `. Hashing state on every request costs time. Leave tracing
off when measuring throughput.

To share or keep a run as one file, add `--movie-out MOVIE` (a new file).
After a run that performs every requested field, or one that a guest-side
halt ends, it writes a `pinch64-movie 2` text file. Line 2 is `core` and the SHA-256 that
identifies the core build's sources and features (the snapshot schema).
Line 3 is `render off`, or the `--render-scale` used with `--render`;
rendering writes guest memory, so it is part of the run. Line 4,
`cartridge save KIND television ntsc|pal clock no|yes`, is what the core
resolved from the image's header and its tables: the save board (`none`,
`eeprom-BYTES`, `sram-BYTES` or `flashram-matsushita|mx29l1100-BYTES`),
the boot television and the Joybus clock. A run with `--disk-drive` alone has no
cartridge, so its line is `cartridge save none television … clock no` with
the television the IPL chose. Then come the
controller script that the run used in the recording format, from `program`
(without a cartridge, the boot disk's SHA-256, or the IPL's without a disk)
and `start boot` (memory choices, save, clock and Pak identities at boot)
to `end N`, `disk-drive IPL_SHA256 [disk DISK_SHA256]` if a 64DD was
attached (with the disk inserted at boot) and one `disk REQUEST
none|DISK_SHA256` line per `--disk-change` at its request, in order,
`mouse PORT` if the run used `--mouse`, one `bio-sensor PORT BPM` line per
`--bio-sensor` in port order,
`voice-unit PORT` and one `say REQUEST WORD|none` line per
utterance at the request it was said before if the run used `--voice-unit`,
one `pak REQUEST PORT none|rumble|controller SHA256` line per
`--pak-change` at the request where it took effect (after any wait for the
guest's serial work), one `cheat XXXXXXXX YYYY` line per code of the `--cheats` file that is on, in
file order (uppercase, one space, comments and blank lines dropped; a file
without codes adds none), one `gameshark REQUEST` line per request before
which the run held the GameShark button (`--gameshark-press`, in increasing
order, only with `cheat` lines),
`halt KIND` if the run halted during its last
request (KIND as JSON `halt.kind`), a `trace` line and the N trace rows,
including the halted request's. The file holds no image,
save or card bytes. JSON `movie_out` gives `requests` (the requests the run
performed), `written` and the file's `sha256`, or `null`; text prints
`Movie written N requests SHA-256 …` or `Movie not written`. A halted run
still fails after writing its movie. A renderer halt depends on the host,
so that run writes nothing, and neither does a run with a refused, skipped
or unfinished Pak or disk change, including a change planned after a halt, or a
`--say` that was not said or not answered. Recording excludes
`--poll-input`, `--roundtrip-after`, `--sd-card`,
`--is-viewer`, `--verify-trace`, `--movie` and the `--until-*` objectives.

```sh
pinch64 cartridge run --fields 600 --input play.script --save start.sav \
  --render --movie-out run.movie IMAGE.z64
pinch64 cartridge run --movie run.movie --save start.sav --render \
  --format json IMAGE.z64 > verify.json
```

`--movie MOVIE` replaces `--input`, `--verify-trace` and `--fields` (a
matching `--fields` is accepted). Supply the same image, starting save and
Paks (the movie supplies its mouse and Bio Sensors, so no option may put a
Pak in their ports), memory choices (`--expansion-pak`, `--buffered-eeprom`) and rendering,
and one `--pak-change REQUEST:PORT=…` per `pak` line at the request it names,
with a card file of the named SHA-256 for `controller`. Other Pak changes are
refused before boot, with the movie's list in the message. `pak` lines name
ports 1–4, come in request then port order, at most one per port and request.
A movie with a `disk-drive` line needs the same `--disk-drive` or
`--disk-drive-ipl` IPL and boot `--disk`, and one `--disk-change` per `disk`
line at its request and in its order, with a disk file whose NDD form
has the named SHA-256 for an insertion (the image's identity, as loaded,
not the guest's later writes to it). A run with another drive, boot disk or
change list, or a 64DD for a movie without one, is refused before the first
request, with the movie's and the run's drive or change list in the message.
A `disk` line's insertion of an image taken out earlier in the run puts that
disk back as the guest left it, whichever file supplies the image.
A movie with a `mouse` or `bio-sensor` line plugs the mouse into that port,
or fits a Bio Sensor of that rate in its Pak slot, at boot; the mouse's,
sensors' and voice unit's ports differ and the start line puts no Pak
there, and no `pak` line names the mouse's port. A movie with a `voice-unit` line (whose port has no Pak in the start line
or a `pak` line) plugs the unit into that port at boot and
says each `say` line's utterance before its request. The unit must take it
there, after the game read the previous one, or the run fails with a
``--movie `say REQUEST WORD`: the unit refused it`` problem; the outcomes
must be `answered`, as for `--say`. JSON `voice_unit` reports them with
`planned` equal to the line's request.
A movie with `cheat` lines applies those codes under the `--cheats` rule
and refuses `--cheats`. The replay's `cheats` SHA-256 is that of the lines'
codes, one per line with a final newline, so it equals the recording's only
for a file already in that form. A code outside the memory that the start
line chooses is refused before boot. The replay holds the GameShark button
before the requests that its `gameshark` lines name, and so refuses
`--gameshark-press`.
A replayed change that takes effect at another request than its line names
fails the run with a problem on stderr; JSON shows it as a `pak_changes`
entry whose `request` differs from `planned`, even when every trace row matches.
A damaged file, a version 1 file (which has no `cartridge` line) or another
`render` value is refused before boot. So is a `cartridge` line that differs
from what this build resolves for the image: a core update that resolves
the image's save board (which can come from the header-hint table),
television or clock differently would run another machine. The message
names both lines, even when the save supplied would no longer fit the
board, and no save, Pak or SD card output is written. Record the run again
with the new build. The script's identity lines refuse other content, media
or memory choices before the first request. `--engine` is not bound, so one
movie can check
both CPU engines. The run then
verifies each request as `--verify-trace` does and reports JSON `movie`
(text lines `Verify`, after `Movie core same|differs recorded … running …`)
with the same `result`, `requests`, `matched` and
`divergence`. JSON `input` is `{"source": "movie", "movie_sha256": ...}`.
JSON `movie.halt` is the recorded halt kind or `null` (text line `Movie halt
KIND during request K`). A movie with a `halt` line succeeds only when the
replay matches every row and halts during the same last request with the
same kind; another kind, a renderer halt or no halt fails with a
`--movie:` problem, and a halt at an earlier request fails as a divergence
or early stop at that request. A replay that halts where the movie has no `halt` line
fails as any halted run does. Halt kinds are part of the movie format:
renaming one makes movies that name it fail.
`movie.core` gives the `recorded` and `running` core identities and whether
they are the `same`. The identity covers only the `pinch64-core` sources and
features: the same core does not mean the same host, renderer or headless
build. Record the commit or binary that made each run. A movie from another
core build is verified, not refused: its first divergence shows where that build first behaves
differently. The state digest also changes when the core's canonical state
encoding does, so treat a `state`-only divergence from another build with
care. The video column depends on the renderer and Vulkan device, as for
`--verify-trace`. `--roundtrip-after N` combines with `--movie` to check a
restored continuation against the recording. A movie file is read up to
64 MiB, which holds more than an hour of NTSC fields.

To exercise the session codec at a specific boundary, add
`--roundtrip-after N` to a second run with the same starting inputs. For
example, replay the 30 requests above with a restore after request 12.

```sh
pinch64 cartridge run --fields 30 --input play.script --render \
  --roundtrip-after 12 --verify-trace replay.trace IMAGE.z64
```

Choose `1 <= N < --fields`. Immediately before request N+1, the runner
encodes the live checkpoint, decodes it and restores it in the same
session. Blank requests count. Script indices and accumulated observations
continue. With `--render` this exercises renderer rebuilding. The bytes
stay in memory. An attached SD card keeps the same base image. Its
changed sectors are part of the checkpoint. Large overlays increase
memory use. Draw counts resume on the rebuilt renderer. AI submissions
still pending at restore become unpaired as described below.

The optional JSON `roundtrip` object (text line `Roundtrip`) gives
`after_request` and `status`. A successful restore adds `bytes` and
`sha256` for the encoded checkpoint. A halt or matched objective before
request N+1 gives `not_reached`. An unavailable checkpoint, decode or
restore error gives `failed` and stops before consuming another input.
Both outcomes fail the command and retain the completed request report.
Check the command exit status as well as the traces. A successful restore
alone cannot establish equivalent continuation, fresh-process compatibility
or durable writes.

To go on from the middle of a run in another process, write a state file
and start from it. `--state-out REQUEST=FILE` (repeatable, one per
request, `REQUEST` less than `--fields`) writes the session's state
before that request, counted from 0 like script fields, to a new file.
`--state FILE` boots the same image with the same launch choices, restores
the state and goes on at that request. `--fields`, `--input` fields and
every request number in the report still count from the first request of
the run that wrote the file, so the same `--input` and `--fields` give the
fields an uninterrupted run gives.

```sh
pinch64 cartridge run --fields 600 --input route.script --render \
  --state-out 480=menu.state --format json IMAGE.z64
pinch64 cartridge run --fields 900 --input route.script --render \
  --state menu.state --shots shots --shot-fields 480..900:30 --format json IMAGE.z64
```

The second run performs requests 480 to 899 only. Its `fields[]` starts at
`index` 481 and its trace rows at 480. Its `state_digest` and its fields
equal the uninterrupted run's, with three exceptions: the first
`picture.delta` is `null`, with `--ai-activity` the buffers that were
queued at the restore count as unpaired, as after `--roundtrip-after`,
and per-request `execution` counters start from engines that have
compiled nothing yet. Every other member that is a total, a counter, a
digest of what the run put out or a first occurrence covers only the
requests this process performed, and so differs from the uninterrupted
run's: the `audio` totals, `cheats.stores`, `eeprom_activity`, Rumble
motor counts, IS-Viewer and SC64 USB text, the native and RSP `execution`
counters, the `--symbols` first exception and the `--until-*` objectives.
The `save` and `paks` initial digests are of the media this process booted
with, before the restore replaced their contents. `--scanout` writes the
last picture this process scanned out. If none of its requests scans one
out, it fails with `no field was scanned out`, where the uninterrupted
run would have written an older picture.

A request number below the state's is never reached. A `--state-out`,
`--roundtrip-after` or `--cpu-interval` there is refused before boot. A
`--shot-fields` selection or `--gameshark-press` there does nothing.

A file is four lines of text and then the session's encoded checkpoint,
the same bytes `--roundtrip-after` exercises:

```text
pinch64-cartridge-state 1
sha256 SHA-256 of every byte after this line
request 480
render-scale 1
```

`render-scale` is `none` for a run without `--render`. The digest binds
the request and the scale to the machine state, so a file with an edited
header or cut short is refused. A file whose digest holds but whose header
has a further line, such as a second `render-scale`, is refused as that. It guards against accidents only: anyone
can compute it again. The values inside the checkpoint are trusted to
come from this build's encoder. Load only files you wrote yourself, and
write them again after a rebuild.

A state is refused unless the second run has:

- the same cartridge image, PIF ROM and build of the core sources;
- the same `--expansion-pak`, `--is-viewer` and `--buffered-eeprom`
  choices, SC64 board, `--sd-card` image and 64DD drive, IPL and disk;
- the same accessory in each controller port: Pak type, Game Boy ROM,
  mouse or other device;
- the same cheat codes, or none;
- `--render` if the first run had it, and then the same `--render-scale`.

It is not bound to the execution engine, the Vulkan device, the input,
`--no-vi-gamma-dither` or
the contents of the `--save` and Pak files. The state holds the save,
Controller Pak and Game Boy RAM contents of its moment, which replace
what the second run booted with. It also holds all of guest memory, so a
file made from a private game is private: keep it out of Git and out of
shared reports. The file is created with mode 0600 on Unix subject to
umask and is never a replacement for an existing file. Its directory must
exist when the run starts. A state above 64 MiB is neither written nor
read.

JSON `states[]` lists each `--state-out` in request order with
`before_request` and `status`: `written`, with the file's `bytes` and
`sha256` (header included), `failed` or `not_reached`. Text prints `State
file written before request N BYTES bytes SHA-256 …`, or `not written` or
`not reached`. A state is taken before anything of its request changes
the session, including that request's cheats and input. If none can be
taken there, because RDP output is pending or the renderer stopped, or
the file cannot be written, the run stops before that request with
`failed`; it does not wait for a later request, as `--roundtrip-after`
does not. The public guests have a state before every request they reach,
because the renderer finishes a request's RDP output within it and a halt
ends the run. A halt or a matched objective before the request gives
`not_reached`. Both fail the run. With `--state`, JSON `state` gives the
file's `before_request`, `bytes` and `sha256` (text line `State file
restored before request N …`).

`--state` excludes what describes a run from its first request or keeps
its own place in it: `--movie`, `--movie-out`, `--poll-input`,
`--verify-trace`, `--input-digest`, `--voice-unit`, `--snap-station`,
`--pak-change`, `--disk-change` and `--code-record`. `--state-out`
excludes what no `--state` run could go on with: `--voice-unit` and a
movie that plugs the unit in, `--snap-station`, and `--poll-input`, whose
place in the input is not in the file. The others can write a state. One
written after a Pak or disk change restores only into a run that boots
with the Paks and disk it held then. Neither option changes the shared
script format, and a state is not a movie: it carries no input, so keep
the script with it.

Use `--input-digest` to compare the controller states delivered to the
worker across runs. Text reports `Input SHA-256` and JSON adds
`input_sha256`. Hash the requests in order, including those that produce
no field or halt. Each contributes 20 bytes, five per port from 1 to 4.
An empty port contributes five zero bytes. A connected pad contributes
`01`, the two button bytes (high first), then X and Y as signed two’s
complement bytes. There is no header or padding.

For the [Slint player](../crates/pinch64-player/README.md#picture-and-input),
set `PINCH64_INPUT_DIGEST=1` before launch. Open Game setup on Home,
choose **Open paused…** and select a cartridge. Inspect **Diagnostics…**.
Before the first request, `session.input_sha256` is the SHA-256 of the
empty string. After playing, compare fresh sessions with matching media,
settings, initial state and request counts. Check the count in
`session.worker_pacing.requests`. Use no frame advance, and check that
no fast-forward or slow motion added unpaced requests (`uncapped_requests`
and `slow_requests` stay 0). With only controller 1 connected and
all controls neutral, each request contributes `01` followed by nineteen
zero bytes. A match establishes the sampled input sequence only. Check
guest polls and outputs separately. Unset the variable for ordinary play.

Use `--controller-polls` with `--input` or the default controller to see
which requests sampled a connected pad. Each request, including `no_field`
and `halted`, then has `polls` in port order 1–4. Each entry is `null` if
there was no connected poll in that request. Otherwise `count` gives the
number of connected button reads on that port. The latest read supplies
`guest_ticks` (RD64B issue time) and `bytes` (decimal reply bytes received
by the PIF, excluding any timeout suffix). When `count` exceeds one,
`first` gives the earliest read's `guest_ticks` and `bytes`. Intervening
reads contribute only to the count. Older reports without `count` leave
the number of reads unknown.

A transfer completing after a request boundary counts only in the request
that issued it. A reply alone does not establish that the game read it from
memory or acted on it. The flag leaves guest execution unchanged and the
fields are absent by default.

For [read-driven gameplay checks](../tools/bench/README.md#test-gameplay-with-a-tas-recording),
`--poll-input SCRIPT` replaces `--input` and enables both reports. Use a
literal `poll-input-v1` line with LF, followed immediately by `program SHA256`,
a matching `start boot` line and the ordinary script syntax with zero-based
**read** indices. Require port one continuously connected, other ports empty
and an exclusive `end` between 1 and 2,048. Request count remains separate.
A request holds the next value until the boundary. Consume zero, one or two
complete observed replies. A second read requiring a different input, hidden
reads or a partial reply fails after the request, retaining its observations.
Exhaustion before another request stops before execution. Discard the session
on refusal. This diagnostic excludes checkpoint round trips and save exports.
JSON `input` records `source: poll_script`, `script_sha256`, the verified
`consumed` count through the last accepted request and a nullable `error`.
Reconstruct positions from the poll counts. Compare reply bytes and their
guest times independently of the offered `input_sha256`.

If fields continue but gameplay stops, use `--cpu-exceptions` to check
whether control reached a guest handler. Each request then includes
`cpu_exceptions` with a `count` of synchronous CPU exception deliveries
and `first` (null when zero). The first sample gives `guest_ticks` at
delivery and the architectural `epc` (16 hexadecimal digits), `cause` and
`fcsr` (unsigned decimal) before the handler runs. Cause bits 6–2 give the
exception code. EPC can identify the branch for a delay-slot fault or
retain an earlier address on nested delivery. Interrupts are excluded.
A guest can handle exceptions normally, so delivery alone does not
establish a failure or change the command's exit status.

To investigate a dark or frozen scanout, add `--vi-memory LENGTH` (a positive
byte count in decimal or `0x` hex). For example, `--vi-memory 307200` follows
a 640 × 240 RGBA5551 buffer when the guest switches between its two addresses.
Compare the first suspect field with the preceding field and with the last
use of that address. Use the same input script and initial save. The probe
also works without a renderer for CPU-drawn fields.

Each completed `field` then includes `vi_memory` with `registers` (14 hex
words in address order from VI_CTRL through VI_Y_SCALE), `physical` (raw
VI_ORIGIN), `length` and `sha256`. The digest covers contiguous physical
bytes at that field boundary under the same rules as `--memory`. It excludes
dirty CPU cache lines and hidden RDRAM. The requested length is independent
of output size, interlace, filtering and cropping. This probe alone cannot
identify the draw that wrote those bytes or prove what the renderer sampled.
No raw pixels are added to the report. Hashing large ranges costs host time.
A `no_field` or `halted` request never repeats a previous probe. Without the
option the v2 report is unchanged.

Add `--render --rdp-draws` to compare that address with the submitted
work. Every request (even `no_field` or `halted`) then includes `rdp_draws`.
Its `targets` list groups `triangles`, `texture_rectangles` (including flipped)
and `fill_rectangles` by pixel-aligned `physical` color base before wrapping,
pixel `width` and renderer `bytes_per_pixel`. The color binding persists
between requests. Counts start fresh each request and cover only commands
accepted by the renderer. The first 16 distinct targets drawn to are listed
in order of first use. `omitted` counts draws to further targets and
`unassigned` counts draws without a known binding. `publications` counts host
round trips that made RDP output visible to the guest (one RDRAM sync,
readback and wait each). Compare it with `PINCH64_RDP_DEFER=0` to see how
many submissions deferred publication batched.

For same-page dependencies, draw up to an integral scissor edge and place
CPU data at the start of the following row. Check the first conflicting
access, then extend the scissor one quarter-line to include that row.
Exercise SP DMA before and after submission in both directions. In
`pinch64-host`'s rendered cartridge tests, compare the clipped fills, CPU
texels, hidden bits and TMEM with both memory modes and with immediate
publication. A same-page texture load still separates submissions even
when the CPU data lies just outside both draws.

For depth dependencies, submit draws with Z comparison and update off
while DMA crosses the bound depth image. Keep the color result and all
guest observations under immediate and deferred publication. Exercise
both DMA directions. Re-enable each Z control separately and check that
a later mode change cannot erase the earlier draw's dependency. Compare
readback with imported and mirrored RDRAM, including hidden bits and
texture feedback. Publication counts can differ across these runs.

Look back over preceding requests for a draw to the displayed buffer.
VI_ORIGIN can point inside an image, and the guest can display an earlier
image while drawing the next. Clipped commands still count. CPU writes,
pixel coverage, completion and actual memory changes cannot be inferred
from command counts alone.

To test repeated synchronous scanout, run
`cargo test --locked -p pinch64-host --features rdp --lib render::readback -- --nocapture`
on a Vulkan device and repeat with `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0`.
Check the [executing memory mode](DEVELOPMENT.md#parallel-rdp-fixtures).
The tests exercise guest CPU writes and RDP submissions, change a single
interpolation neighbor, switch modes and compare a later noisy field
and a native dump with fresh scanout. When measuring cost, pair a stable
source with a changing one and an RDP submission workload. Check
each field's RGB digest, guest ticks and PCM, including after restore.

Each field request also drains the guest audio the AI read from RDRAM during
it, before any host resampling. A request with captured audio reports its
frame count, the AI clock (`clock_hz`) and `clocks_per_sample` (DACRATE + 1)
of its last frame, `segments` (`frames`, `clock_hz`, `clocks_per_sample` for
each contiguous rate in order; two or more when the guest changed its rate
during the request, with the text form adding `segments
F@CLOCK/CPS+...`), `pcm_sha256` and `incomplete`. The digest covers all the
request's frames as interleaved big-endian signed 16-bit left/right pairs,
the byte order AI reads. A capture is `incomplete` when the core dropped
frames past 65,534 in one request. Frame counts include only
captured frames. The report also gives the run's total `frames`, the digest of all
frames in order and whether any request was incomplete. Because the capture
is drained each request, it does not fill across requests. Like the scanout
digest, the PCM digest is a regression observation of Pinch64's AI model,
unless a test derives the expected PCM from the guest's own data.

Check `save.busy` before treating a save export as completed guest progress.
It is true if an accepted EEPROM write or FlashRAM operation is still pending
after the last request. Text output flags that case too. A successful
`--save-out` writes only committed bytes, even when `busy` is true. The run
does not wait for programming or include it in the raw file. A false value
does not establish that the game issued every intended write.

The report is printed once the field requests have run. Exit status 1 means
a halt without `--until-output`, a missing requested output marker,
an unmatched or unobservable `--until-memory` objective,
an unmet `--require-native-retirement` or `--require-rsp-segment` check,
an unreached `--cpu-interval` or CPU compilation during a stopped interval,
a range that is not observable guest memory (its `sha256` is `null`),
no completed field when `--vi-memory` was requested,
an unconfirmed `--scanout` export because there was no scanout or a write
or sync failed (`scanout_written` is `false`), a requested `--pak-out`
with `written` set to `false`, an SD export with `sd_card.written` set to
`false`, or a `--save-out` file that
was not written, because the image has no save board or the write failed
(`save_written` is `false`), a `--code-record` file that was not
written (`code_record.written` is `false`), a `--retire-record` file that
was not written (`retire_record.written` is `false`), or a `--code-replay-out` file
that was not written because the replay was not clean or the write failed
(`code_replay.out` is absent), a `--state-out` file that was not written
(its `states[]` `status` is `failed` or `not_reached`), a `--shots`
picture that could not be written, which also ends the run after its
request, a `--route` whose `status` is not `completed` (a wait that timed
out, a missed mark, or a run that ended before the route did), or a
`--route-script-out` file that was not written
(`route.script_out.written` is `false`); the reason is also written to
stderr.

A failure before the first request also exits 1. Text mode writes only to
stderr. With `--format json`, stdout contains a separate startup result.
For example, when the build lacks the requested renderer, the result is

```json
{"format":"pinch64-cartridge-startup","version":1,"outcome":"unsupported","stage":"renderer","requests_attempted":0}
```

Check `format` before interpreting a report. Startup stages are
`output_paths` (destination checks, including an existing
`--sd-card-out`, `--disk-out`, `--code-record`, `--movie-out`, `--state-out` or `--route-script-out` file, a `--state-out` or `--shots` directory that does not exist, and another output inside the `--shots` directory), `read_image` (also the `--sd-card` image and 64DD IPL and disk images), `read_save`,
`read_pak` (Pak files or conflicting assignments), `boot`
(including image or save rejection), `input` (script or movie loading or validation, a movie whose request
count differs from `--fields`, a roundtrip boundary outside the request budget,
a `--state-out` request given twice, a `--state-out`, `--roundtrip-after` or
`--cpu-interval` request outside the requests the run performs,
`--state-out` with a movie that plugs in a Voice Recognition Unit,
a `--route` file that cannot be read, is not a route of this version, has
a malformed line (the message names it by number and never repeats it),
a picture of another grid than
the route's, a name given twice, a line out of field order such as a
script line after its segment's wait field, or names another program,
or `--route-script-out` with hardware that a declared start excludes),
`contract` (`cartridge rollback` writing its session contract or refusing
another peer's), `resume` (a `--state` file that cannot be read, is not a
state file of this version, is damaged or cut short, has a header line
this build does not read, does not precede the
last request, was written at another `--render-scale`, or that the
booted session refuses: another image, build, memory size or other launch
hardware, port accessories, cheats or `--render` choice; also
`cartridge rollback --resume`), `room` (`cartridge room` not meeting the other player or its
terms) and `renderer`. Only a missing `rdp` build feature gives `unsupported`.
Other startup failures, including Vulkan initialization failures, give
`error`. A capability refusal can also give `renderer_refusal` with the
stage, property and compared values. If the missing capability prevents
mirroring, `import_blocker` explains why import could not be used.
Details on stderr can include local paths. A halt during the first
request still produces the ordinary run report. Usage errors exit 2 before
either report is available.

`--expansion-pak`, `--is-viewer` and `--sd-card` (with `--sd-card-out`)
choose the session's launch hardware, as for `cartridge boot`. The Expansion Pak raises the renderer's guest RDRAM
extent to 8 MiB. Actual upload and readback ranges depend on the
[renderer integration](ARCHITECTURE.md#cartridge-host-session).
With `--is-viewer` the report ends with the guest's text (`is_viewer` in
JSON: `output`, `bytes`, `dropped`). `--until-output TEXT` stops after the
field request in which the text first appears without a gap in the capture
(`output_found`). A missing marker exits 1. A halt in the same request as a
found marker is reported without failing the run on its own.

```sh
cargo run --locked --release -p pinch64-headless --features rdp -- cartridge run \
  --fields 6000 --expansion-pak --is-viewer --render --until-output "Finished in" ROM.z64
```

For rendered runs the text output names the timing contract and CPU and RSP
engines. JSON preserves the device description and adds `timing_contract`
and the [renderer_profile](GRAPHICS_STRATEGY.md#device-capability-record)
of the attached renderer, including after a restore. Check `execution.engine`
for native CPU selection (absent for reference). With a `native-rsp` build
use `--rsp-block-stats` and record `rsp_blocks.enabled`. Builds without that
feature use the reference RSP here. Check counters for actual native work.
Renderer selection alone establishes no pixel, state or timing result.
Full-report comparisons can reject old reports or different native-source
hashes. Keep provenance with each run and check the comparison's scope.

The JSON form is `{"format": "pinch64-cartridge-run", "version": 2, ...}` with
`pinch64_version`, `host` (`os`, `arch`), `cartridge_sha256`, `renderer` (device description or `null`),
`requested_fields`, `input` (`source`: `script` with `--input`, plus
`script_sha256`, the SHA-256 of the script file's bytes including comments
and `program`/`start`/`end` lines; `movie` with `--movie`, plus
`movie_sha256`; `route` with `--route`, plus `route_sha256`; or `default` for controller 1 connected
with nothing held and ports 2–4 empty. `input_sha256` (`--input-digest`)
instead hashes the states delivered; more `source` values may be added),
`fields[]` (`index`, counted from 1 at the first request of the whole run
even after `--state`, `outcome`, `ticks`, `scanout`:
`null` or `{capture_stage, width, height, rgb_sha256}`, `audio`: `null` or `{frames,
clock_hz, clocks_per_sample, segments, pcm_sha256, incomplete}`, and
`picture`: `{luma, delta}` with `--picture-stats` for a field with a
picture), `audio` (`frames`,
`pcm_sha256`, `incomplete` for the whole run), `halt` (`null` or `{kind,
detail, pc, ticks}`; `ticks` is the guest time in nominal CPU ticks, memory
stalls included, where the session stopped and `pc` is the CPU's next, unexecuted instruction: the faulting
instruction for a CPU stop, the exception vector being re-entered for
`stalled_*`, and the instruction after the last retirement for RSP and render
halts), `memory[]` (`physical`, `length`, `sha256`), `scanout_written` and
`state_digest`, `expansion_pak`, `save` (`null` for an image without a
recognized save board, otherwise `{kind, bytes, initial_sha256, final_sha256,
changed, busy}`: `kind` is `eeprom`, `sram` or `flashram`, and the digests cover
the board's committed bytes at boot and after the last request), `eeprom_activity`
(`null` without EEPROM, otherwise `{writes_accepted, writes_busy, reads_busy}`),
`save_written`, `paks` when accessories are mounted, `is_viewer` with
`--is-viewer` and `sd_card` (`written_sectors`, `sha256` of the image with
them applied, and `written` when export was requested) with `--sd-card`,
`disk` (`inserted`, then `written_blocks` and `sha256` of the disk in the
drive with them applied, and `written` when export was requested) with
`--disk`, `--disk-change` or `--disk-out`, `disk_changes` after a `--disk-change`,
`disk_drive` (`ipl_sha256`) with a 64DD attached,
and `code_record` (`lines`, `changes`, `loads`, `reads`, `dropped`, `written`, `stores`) with `--code-record`, `code_replay` (with `out` after a written `--code-replay-out`) with `--code-replay`, `code_replay_out` after a written `--code-replay-out`, `code_verify` with `--code-verify`, `retire_record` with `--retire-record`, and `memory_written` with `--memory-out`.
`--state` adds `state` (`before_request`, `bytes`, `sha256`), `--state-out`
adds `states[]` (`before_request`, `status`, and `bytes` and `sha256` once
written), `--shots` adds `shots[]` (`request`, `file`, `signature`) and
`--route` adds [`route`](#routes) (`sha256`, `grid`, `status`, `timing`,
`actions[]`, and `script_out` with `--route-script-out`).
`--no-vi-gamma-dither` adds `vi_gamma_dither`, always `false`.
`--discard-draws` adds `draws_discarded`, always `true`: RDP commands and their
timing ran without a renderer. Memory that the guest draws into, and the state
digest with it, can differ from a `--render` run, and so can a guest that reads
its pixels back.
The optional `engine` member is `fast` if the
[fast engine](ARCHITECTURE.md#fast-engine) ran the guest at the end.
Opt-in native runs include the
[`execution` counters](#opt-in-cranelift-cpu-diagnostic). With `--cpu-requests`, each field
also has [per-request `execution`](#measure-a-native-cpu-interval). Consumers ignore
unknown fields. Removing or changing one needs a new version. Version 2 replaced version 1's per-field and halt
`retired` with `ticks` when memory stalls separated guest time from
retirements ([#497](https://github.com/boburning/pinch64/issues/497)).

**Guest timing.** Each run reports `timing` with `schema: 1`, the
`requested` profile and an ordered `effective` array. A profile has
`name`, `version` and `costs`. The version identifies the guest timing
rules, independently of the report schema, host or code generator. The
two fixed profiles in the product core are:

| Name | Version | Costs set by the profile |
| --- | --- | --- |
| `exact` (default) | 1 | `{}` uses the machine's device, pipeline and cache timing. |
| `fast` (`--fast`) | 1 | `slice_ticks: 3072` maximum CPU slice, `burst_instruction_ticks: 1` per burst instruction, `line_fill_ticks: 44` per instruction or data fill, `rsp_half_ticks: 3` per RSP word. |

Each entry in `effective` gives an `event`, zero-based `request`, guest
`ticks` and the `profile` in effect from that point. The first request
starts at `boot` or, with `--state`, at `restore` with the saved profile
and clock. A `switch` marks the actual handover between instructions.
Even with `--fast`, boot starts on exact timing. A switch can come later
in the same request or never happen. A Snap Station `reset` starts a new
clock before the indicated request, even if that request's input fails.
An in-place `--roundtrip-after` continues the same history. No requests
means an empty history. Text gives the requested and effective names
and versions with each boundary.

The rendered run's `timing_contract` summarizes this history as `exact`,
`fast`, `mixed` for both or `none` for no requests. It remains available
if the renderer fails to restart after a reset. Older v2 reports
without `timing` can say `exact` even for a fast run. Check the build
and launch options independently. Guest time, digests and pictures can
differ across profiles. A [route comparison](../tools/bench/README.md#compare-one-route-on-two-machines)
can still judge the actions within their declared tolerances.

To investigate silence, run `pinch64 cartridge run --ai-activity --fields 600
--format json ROM.z64`. Each request gains an `ai_activity` object (also
shown on the text field line). `submitted_buffers` counts accepted AI_LEN
writes, including empty entries. `submitted_frames` counts their stereo
frames. Writes ignored by a full FIFO contribute neither.

At submission, the four `sp_*` counters compare the latest SP DMA write
to each backing word with the word at AI_LEN. For example,
`sp_nonzero_to_silent` counts nonzero SP output that is already zero at
submission. Only writes since the last accepted submission of that word
or the start of observation count. A restore forgets old markers. Draining
a report keeps them. The sum can be less than `submitted_frames` when
there is no matching write. Tracking uses one optional bit value per
backing word (up to 2 MiB for 8 MiB of RDRAM), without retaining PCM.

This is an address overlap. Boot clearing can supply an old zero, other
writers can intervene, and equal activity need not mean identical samples.
Look for repeated overlap in the active interval before investigating an
RSP mixer. The counters cannot identify a task or prove which writer
supplied the final data.

Each frame sampled by AI increments one counter. `silent_to_silent`,
`silent_to_nonzero`, `nonzero_to_silent` and `nonzero_to_nonzero` compare
backing RDRAM at submission with the device read at playback. Silent means
both channels are zero. A transition can reflect later writes or a change
in what the device reads. `unpaired_silent` and `unpaired_nonzero` cover
frames without a mapped submission observation, including buffers pending
at enable or restore. Queued frames keep their observations across requests.
A request with no samples can still submit work, and a buffer submitted
earlier can play without a new submission. The six sample counters sum to
the request's audio frame count when capture is complete. They precede
host resampling and cannot establish audibility or identify the writer.

For homebrew that declares 4 or 16 Kbit EEPROM and assumes back-to-back
writes, `pinch64 cartridge run --buffered-eeprom` commits an accepted block
when the SI read reply completes. Other boards refuse this launch. The text
report identifies buffering and JSON adds `"buffered_eeprom": true` only
when selected. Omitting the flag keeps the normal programming interval.
Keep a backup of the original save and use a separate export. Changing the
timing cannot repair missing data.

The EEPROM counters cover cartridge Joybus commands at the time of each
exchange. `writes_accepted` counts commands that started programming.
`writes_busy` and `reads_busy` count commands that encountered ongoing
programming. These are run totals, so contention can appear even when
`save.busy` is false at the end. Text reports flag contention when either busy
count is nonzero. Guests can retry busy commands. Verify persistence with the
committed bytes and a cold restart.

`--save FILE` boots with the file as the board's committed bytes (exact board
size, at most 128 KiB; an image without a board refuses it) and only reads it.
`--save-out FILE` writes the committed bytes after the run, changed or not,
through the same staged replacement as the desktop save writer. It fails the
run for an image without a board. Before running, the diagnostic refuses an
output that aliases the cartridge, starting save, Controller Pak input, script or another
output. Only committed bytes are
digested and written: a FlashRAM erase or program, or an SRAM DMA or PIO
write, still in flight after the last request is left out, as at power-off.
Together they show whether a program that saves without input writes its save
in a run and reads it back after a cold restart.

The two digests are different kinds of evidence. A guest memory digest, such
as the framebuffer the VI reads, can be derived from the program's source.
The scanout digest is the renderer's VI output on the reported device. It is
a regression and comparison observation for that device and paraLLEl-RDP
revision. It is not an expectation derived independently of Pinch64. It is
defined here over RGB8 and is separate from the XRGB8888 video digest of
`pinch64_host::trace_line`, which also serves the M1 direct-load
session's RGBA5551 framebuffer conversion. For a
5-bit source channel only the upper five bits of each scanout channel are
specified. The VI's output geometry is not the framebuffer's: on lavapipe the
authored case below scans out its framebuffer one line lower, with blank
edge columns and lines. Compare pixels away from those edges.

```sh
cargo test --locked -p pinch64-headless --test cartridge_run
cargo test --locked -p pinch64-headless --features rdp --test cartridge_run -- --nocapture
```

The authored guests boot through libdragon's compatibility IPL3. One fills
the 640 x 240 framebuffer with green through CPU stores. The other also
submits a FILL-mode red rectangle through DPC_START and DPC_END. The test
derives the expected framebuffer digest from those stores and that command
list. It checks the scanout pixels inside and outside the rectangle. It also
checks that every field and a second process give the same digests.
Without a renderer, the RDP guest halts at the DPC_END store and the command
exits with status 1.
The state-file tests take the uninterrupted run as the expectation: a
second process that starts from a state must report the same later fields,
trace rows, pictures and final state digest. Their guests fold every poll
reply into RDRAM, sound and the picture, so the result depends on the
whole input history. They also check each refusal above, a state with a
save, a Controller Pak, cheats, the Expansion Pak and the native engine,
and, on Unix, a write that fails under a file size limit. A state above
64 MiB is not reached by a public guest, so only the read limit is
tested. The picture tests recompute each signature, `luma` and `delta`
from the written PPM pixels by the rule above, and compare the middle of
one signature with a literal derived by hand from the guest's rectangle;
the pixels themselves are the renderer's.
A third guest plays one 64-frame AI buffer from its own payload at the
slowest rate, so it spans field requests. The test expects those exact
frames, in order, at the programmed rate, from the field digests and the run
digest. A fourth plays its buffer at
DACRATE 1522, waits for AI_LEN 0 and plays it again at DACRATE 2207 within
one request; the test expects all 128 frames and both segments.

### Routes

A fixed-field script fails on a machine whose guest timing differs: a
press that answers a dialogue on one comes hundreds of fields early or
late on another. `--route FILE` (with `--render`) takes the controllers
from a route instead of a script. A route waits for the picture before it
goes on, and records the request at which each named picture is first
seen, so that the same route can run on two machines and
[`route_compare.py`](../tools/bench/README.md#compare-one-route-on-two-machines)
can compare when each action happened. On the same two completed reports,
[`route_audio.py`](../tools/bench/README.md#compare-audio-in-play)
compares guest audio frame counts over equal field spans after a named action.
For a research build that logs per-request clocks, the
[thread CPU reader](../tools/bench/README.md#measure-emulation-thread-cpu-in-play)
measures that span using the same process's report and stderr.
The [save check](../tools/bench/README.md#check-a-save-made-in-play)
uses two prefixes of the resolved script and two cold boots to check
progress carried by the ordinary cartridge save. With `--pak PORT` it
checks progress carried by the
[Controller Pak](../tools/bench/README.md#carry-a-controller-pak) in
that port. With `--retire-record`, the
[map share reader](../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map)
scores a code map against the instructions that the route's play retired.

A wait retimes input to follow the picture, which the rule in
[Agent control](#agent-control-and-reproduction-qualification) forbids
for a recording. So a route's results are evidence within its tolerances
only: that these pictures appeared in this order under this input, and
when. They are never exact evidence, and never evidence that either
machine is accurate. A difference in an action's `request` or `ticks`
between two machines says that they differ, not which is right. What
reproduces a route run exactly is its resolved script
(`--route-script-out`), on the same machine. A wait compares renderer
pixels, so where it resolves can depend on the Vulkan device and
paraLLEl-RDP revision, as signatures do. A route file made for a private
game, its signatures, its resolved script and the reports of its runs are
private: keep them out of Git and out of shared reports. The report has
the route file's SHA-256 and the names of its actions, never its path or
lines.

A route is a headless-only file. It does not change the shared script
format, whose parser reads its script lines:

```text
pinch64-route 1
program SHA-256 of the cartridge image
grid 32x24
40 0x1000 0 0
41 0x0000 0 0
60 wait title picture 32x24:HEX tol 6.00 hold 2 max 900
0 0x8000 0 0
2 0x0000 0 0
30 mark star picture 32x24:HEX region 2,1,10,4 tol 8.00 max 3000
end 200
```

- The first line names the grammar and is exactly `pinch64-route 1`.
  `count reads` did not change that number: a build from before the
  line refuses a route that has it. `program` is required and must name
  the booted image. `grid COLUMNSxROWS` is optional and defaults to
  `32x24`; each side is from 1 to 64. Every picture in the file is a
  [signature](#headless-cartridge-field-runs) of that grid, as `--shots`
  reports them at 32 by 24. `#` starts a comment. A route has no `start`
  line.
- The remaining lines form segments. A segment is a script of its own:
  its lines are script lines for ports 1–4, their fields count from the
  segment's first request, and it starts as a script does, with
  controller 1 at rest and ports 2–4 empty, whatever the segment before
  held. The first segment starts at request 0. The lines of a segment
  come in field order. To keep a button held across a wait, give it again
  at the next segment's field 0, which is the very next request.
- `F wait NAME picture SIG [region X0,Y0,X1,Y1] tol T [hold K] [loop L]
  max N` is the last line of its segment, with its parts in this order.
  The wait is armed at the segment's field `F`. From that request on, the
  segment's input holds and each request's picture is compared with
  `SIG`. The wait is satisfied by the `K`th request in a row that matches
  (`hold`, 1 if omitted). The next segment's field 0 is the request after
  that one. If the `N` requests from the armed one on do not satisfy it,
  the run stops after the last of them with `wait_timed_out`, and no
  later input is used. `K` is at most `N`.
- `loop L`, with `0 <= L < F`, repeats input while the wait is pending,
  so that "tap A until the picture shows" needs no picture of each page
  in between. The segment's fields `L` to `F - 1` then go round: the
  request `j` after the wait's field (`j` from 0) has the input the
  segment's script gives for field `L + j mod (F - L)`, on every
  controller. For example, `0 0x8000 0 0`, `1 0x0000 0 0` and `2 wait …
  loop 0 …` hold A on the segment's even fields and nothing on its odd
  ones, counted from the segment's first request, which is request 0
  only in the first segment. Everything in the looped fields repeats
  each round, a line that plugs a controller in or takes it out
  included: a pad plugged in at a field inside the loop and absent
  before it is absent again at the start of each round and plugged in
  again at that field. A route's lines change no accessory: a Pak stays
  as the run mounted it, and `--pak-change` does not go with a route.
  When the wait is satisfied the loop stops wherever it is, and the next
  segment starts at rest as after any wait. A script line at field `F`
  itself would never apply and is refused. A mark takes no `loop`.
  A looped tap answers at the first round that lands, so the moment
  depends on the loop's period: two machines that differ by one field
  can come to differ by up to one period at each such wait, and the
  difference carries into every later request. Keep loops short, and use
  a wait without a loop where the exact moment matters.
- `F mark NAME picture ...`, with the same parts, steers nothing. It is
  armed at its segment's field `F` and stays armed through later
  segments, until `K` requests in a row match or `N` requests have
  passed. Several marks can be armed at once. A mark that is not matched
  within its `N` requests, or before the route ends, is `missed`: the run
  goes on to the route's end, and then fails with `mark_missed`.
- `end F` is the last line. The run performs the requests before the
  last segment's field `F` and stops there, as a script's `end` names the
  first field it does not cover. `end 0` after a wait stops with the
  wait.
- `count reads` is the first line of a segment whose fields count
  controller reads and not requests: see
  [Segments that count controller reads](#segments-that-count-controller-reads).
- A picture matches when its distance from `SIG` is at most the
  tolerance. `tol` is a decimal with two places from `0.00` to `255.00`,
  in units of mean cell difference: `tol 6.00` allows a distance of 600.
  `region` compares only the cells with `X0 <= x < X1` and `Y0 <= y <
  Y1`, counted from the top left, and the distance is then the mean over
  those cells alone, so a picture that differs only outside the region
  matches. A request without a picture matches nothing and ends a row of
  matches.
- A name is 1 to 32 of the characters `a-z`, `0-9`, `_` and `-`, and
  names an action once in the file.
- A number of the route has one spelling: decimal digits with no sign
  and no leading zero, so `0` and `10` and neither `00` nor `010`. That
  holds for the field that starts any line, `end`, `hold`, `loop`,
  `max`, the corners of a `region`, the sides of the `grid` and the whole
  part of `tol`. The buttons and stick values of a script line are the
  shared script format's.
- One field gives a controller once: a second line for the same
  controller at the same field is refused at that line.

`--fields` is the most requests the run may take, as with
`--until-memory`, and the report has the requests performed. The route
reads each request's scan-out after the request and chooses only the next
request's controllers. For a segment that counts reads it also takes how
many times the request read controller 1. It reads nothing else of the
guest and advances no time. Take signatures for a route from `--shots` of
a run on the machine you author on, and tolerances from `--picture-stats`
and from the `best` distances of a failed run.

An action sees only the requests from its armed one on. If its picture
already shows when it is armed, it matches at once and its `request`
equals its `armed_request`. That says "already showing", not when the
picture appeared: two machines on which it appeared at different
requests both report the armed request. To record when a picture
appears, arm its action before the earliest request at which it can
show, and treat a match at the armed request as no measurement.

To check that a route does not hang on one request, run a copy of it
with idle requests added, on the same machine: for example a wait armed
a few fields later, or a few fields more before a press in a segment
that counts requests. The copy is another file with the same actions.
Compare the two reports with
[`route_compare.py --same-actions --align NAME`](../tools/bench/README.md#compare-one-route-on-two-machines),
where `NAME` is the first action in play. If the route follows the game,
its later actions come within the window, and the result says that the
route files differ. A route whose play fails in the copy times input by
requests where the game times it by its own frames:
[count reads](#segments-that-count-controller-reads) in that segment.

What else an author runs into:

- A route is one line of segments. It has no branch, no choice between
  two pictures and no wait for a picture to go away: an action waits for
  one picture to show.
- A wait's match is known after its last matching request, so the first
  input that follows it is on the next request. Nothing reacts within
  the request that shows the picture.
- The requests of `--state-out`, `--shot-fields` and `--cpu-interval`
  are counted from the run's first request, as without a route, and not
  from a segment's. After a wait, the request they name is not the same
  moment of the game on two machines.
- A side of the grid is at most 64 cells, a route file at most 16 MiB
  and a field or count at most 4294967295.
- A refusal names the line by its number and what was expected there.
  It never repeats the line or a signature.

JSON `route` has the file's `sha256`, the `grid`, a `status`, a copy of
the run's `timing` and `actions[]` in file order. Each action has `name`, `kind` (`wait` or
`mark`), `status`, `armed_request` (`null` if the run stopped before its
field) and `best`: the `request` and `distance` of the closest picture it
was compared with, the first such, or `null` if it saw none. A `matched`
action also has `request`, the first request of its matching row,
`ticks`, that request's `fields[].ticks`, its `distance`, and
`last_request`, the last request of the row: `request + K - 1`, and
`request` itself without a `hold`. A wait's next segment starts at its
`last_request + 1`. Requests
count from 0 like script fields, so request 12 is the `fields[]` entry
with `index` 13. An action's `status` is `matched`, `timed_out` (a wait),
`missed` (a mark), `pending` (armed when the run stopped short of the
route's end) or `not_armed`. The route's `status` is `completed`,
`wait_timed_out`, `mark_missed`, `budget_exhausted` (`--fields` ended
first), `halted` (the machine halted, even in the route's last request)
or `interrupted` (something else stopped the run, such
as a state or picture that could not be written). Only `completed`
succeeds. JSON `input` is `{"source": "route", "route_sha256": …}`. Text
prints `Route STATUS grid G SHA-256 …`, then one line per action:
`Action NAME KIND request N ticks T distance D` for a match, `Action NAME
KIND STATUS armed N best request N distance D` (or `best none`)
otherwise, and `Action NAME KIND not_armed`. `last_request` is in JSON
only.

A route with at least one segment that counts reads also has `reads` in
JSON `route`: `segments`, how many such segments had a request,
`counted`, the reads of controller 1 counted in them, and `late`, how
many of those came after their request's first read where the script
gives them other controllers. Text prints `Route reads segments N
counted N late N` after the action lines. A route without such a segment
has neither. The report stays `pinch64-cartridge-run` version 2.

`--route-script-out FILE` writes the controllers the route applied as a
script for `--input`, to a new file with mode 0600 on Unix subject to
umask: `program`, the `start boot` line of this run, one line per change
at its request and `end` at the number of requests performed. The
changes are those applied, a loop's rounds included. The script is by
request for a segment that counts reads too: it has the controllers of
each request performed. It is
written however the run ended. An `--input` run of that many `--fields`
with the same image and options performs the same requests and ends in
the same state on the same machine:

```sh
pinch64 cartridge run --fields 9000 --route play.route --render \
  --route-script-out play.script --format json IMAGE.z64
pinch64 cartridge run --fields 4312 --input play.script --render \
  --format json IMAGE.z64
```

where 4312 is the first run's `route.script_out.requests`. JSON
`route.script_out` has `requests`, `written` and the file's `sha256`;
text prints `Route script written N requests SHA-256 …` or `Route script
not written`. Because the script declares its start, the option is
refused with what a declared start excludes, such as `--is-viewer` and
`--sd-card`.

`--route` excludes what fixes the input or the request count before the
run: `--input`, `--poll-input`, `--movie`, `--movie-out`,
`--verify-trace` and `--roundtrip-after`. It excludes the other stop
rules, `--until-memory` and `--until-output`. It excludes `--state`: a
state file does not say where in a route it was taken. It excludes
`--pak-change`, `--disk-change`, `--say` and `--gameshark-press`, which
change the machine before a request named by its number: after a wait
that number is another moment of the game, and the resolved script
would not carry the change. `--route-script-out` excludes the same
options. `--state-out`,
`--shots`, `--picture-stats` and `--input-digest` work with a route, and
a state written under a route goes on with `--state` and the resolved
script as `--input`.

The route tests use a guest that asks a question: black while it counts
fields, white for six fields in which it takes the A button, then green
over blue if A came in time and red if not. A one-line cheat file changes
the count, so one image runs as two machines that ask eight requests
apart. A fixed script written for the first answers it there and is too
early on the second. One route file answers on both, and its wait reports
requests eight apart. The tests read what each request shows from the
pixels of its `--shots` file and derive the expected requests from that
and the route's lines. The route's pictures are written by hand from the
guest's colours, compared inside the scan-out's border, so no expected
picture or request comes from the route code. They also check a mark
with `hold`, a region whose picture differs outside it, a wait that
times out, missed marks, too few `--fields`, a resolved script that
cannot be written, each refusal above, that no refusal repeats a
signature, that
the resolved script repeats the run's fields and final state digest on
both machines, and
that a state written under a route goes on with that script. A route
that taps A in a loop until the answer shows answers on both machines,
and its resolved script, whose taps the test writes out from the loop's
rule, repeats each run. A route with two waits that hold, input on
controllers 2 to 4, tabs and carriage returns resolves to a script the
test writes out by hand. The reports of one
route on both machines are also saved and given to
[`route_compare.py`](../tools/bench/README.md#compare-one-route-on-two-machines), whose counts the test
derives from the eight requests between the machines. A copy of the
route with one idle request more before its press is compared with
`--same-actions`, and the answer comes one request later. The
[frame counter](../tools/bench/README.md#count-frame-flips-between-actions)
reads a report with `--vi-memory 1`, and for a game that sets VI gamma
dither only one recorded with `--no-vi-gamma-dither`. The rendered test
locates the first
white picture and the first green-over-blue answer in the PPM pixels.
Those requests bound the elapsed guest ticks and one flip to a different
picture, including the answer and excluding the onset of white. A second
guest sets VI gamma dither and samples half of each 640-pixel row. At
successive flips it shows a picture, the same picture in another buffer,
the same again with other bytes in an unsampled column, and a visible
change. Recorded with `--no-vi-gamma-dither`, the three stills have one
digest and the counter reports three flips and one frame. Recorded
without it, no two stills have one digest and the counter refuses. Both
runs have the same guest state, ticks, VI probes and marks, the two write
the same state file, and each goes on from the other's. The route
state machine and parser have unit tests on hand-written signatures. Not
covered: a route on two different Vulkan devices, a request without a
picture in a rendered run, a halt under a route (unit tests only for
both), pictures that are close
but not equal to their signature, since the public guest's are exact,
and a request with no read between requests with one in a rendered run
(unit tests only).

#### Segments that count controller reads

Most games sample their controllers once for each of their own frames, and one
game frame can take one request or several. Input counted in requests is
input counted in time. When one request is added before it, or a frame
takes a request longer, the input lands on another game frame, and one
frame early or late can change play: a strike misses, or a walk steered
by the camera goes past a door. Tool-assisted movies avoid this with one
input per controller read. A segment does the same when its first line
is `count reads`, as the last segment of these lines of a route:

```text
300 wait menu picture 32x24:HEX tol 6.00 hold 2 max 900
0 0x1000 0 0
2 0x0000 0 0
40 wait play picture 32x24:HEX tol 6.00 max 900
count reads
0 0x0000 80 0
25 0x8000 80 0
27 0x0000 0 0
60 wait door picture 32x24:HEX tol 6.00 max 600
end 0
```

- The line is exactly `count reads`. It has no field and comes before
  every other line of its segment. A segment has it at most once. Each
  segment is still a script of its own, so the next segment counts
  requests again unless it has the line too.
- A read is a connected button read of controller 1: the `count` that
  `--controller-polls` reports for port 1 in a request, which takes a
  read in the request that issued it. The segment's count is the reads
  counted since its first request, and starts at 0.
- Every field number of the segment is a value of that count: the
  fields of its script lines, the field at which a `mark` or its `wait`
  is armed, a wait's `loop L` and `end F`.
- Each request has the controllers that the segment's script gives for
  the count before the request, on all four ports. After the request
  the count goes up by the reads of controller 1 in it, which can be
  none.
- A wait or mark is armed at the first request that begins with the
  count at or past its field. A request with two reads steps over a
  field, and an action at that field is armed at the next request. The
  request whose reads reach `end F` has no next one, so it arms every
  mark the segment has left and compares it. A route therefore never
  completes with a mark it did not compare. Such a mark has one request
  to match in, so with `hold 2` or more it is always missed.
- While a wait with `loop L` is pending, the fields `L` to `F - 1` go
  round by the count: a request that begins at the count `F + j` has
  the input of field `L + j mod (F - L)`.
- `end F` stops the run after the request in which the count reaches
  `F` or passes it.
- `hold K` and `max N` still count requests. So does every request in
  the report: `armed_request`, `request`, `last_request` and the
  request of `best`.
- Controller 1 stays plugged in. A `FIELD none` line in such a segment
  is refused, because the reads of an absent controller cannot be
  counted. `FIELD port P none` is as elsewhere.

The run observes the reads itself. `--controller-polls` is not needed,
and `fields[].polls` is in the report only with that option. JSON
`route` then has `reads`, described with the report above. A route
without `count reads` runs and reports as it did before the line
existed.

The limits:

- One request holds one value. When a request has two reads and the
  script gives the second other controllers than the first, both reads
  saw the first one's. The second is counted as `late`, and the run goes
  on. The input written for a late read is seen at the next request
  only if the script still gives it then: a press shorter than a
  request's reads may never be applied. Check `reads.late` before you
  rely on a frame-exact press. A script line at a count that begins a
  request is never late, and a read at or past `end F` is not counted
  as late.
- Only the reads of controller 1 are counted, and ports 2 to 4 follow
  that count. A game that reads controller 1 more than once in a frame,
  or outside its frames, moves the count with those reads.
- A segment in which the game never reads controller 1 stays at its
  field 0. A wait or mark at a later field is never armed, so its `max`
  never starts, and an `end` past 0 never comes. The run then ends by
  `--fields` with `budget_exhausted`. There is no status of its own.
- The picture still decides a wait, after a request, so the first input
  after a wait is still on the next request.
- The count is of this run on this machine. The resolved script is by
  request, as always.

Count requests in the segments for menus, loads and logos. A game there
may not read the controller at a steady rate, and a wait for the picture
is what carries the route across machines. Count reads in the segments
for play, from a wait that play has started, where a press must land on
one frame of the game.

For `count reads` the question guest of the route tests reads its
controllers once in each field, twice, or only before it starts the VI.
A route waits for the
question by requests and then counts reads. The test takes the reads of
each request from `--controller-polls` and the input of each read from
the route's lines, written out by hand, and checks the bytes that the
guest read from controllers 1 and 2 in each request, the request the
run ends at, `reads` and the text line. With two reads in a request the
two reads at which the input changes are late. The same run without
`--controller-polls` has the same report less `polls`, and its resolved
script repeats its fields and final state digest. The same lines without
`count reads` report no `reads`, take eight requests for the eight
fields whatever they read, and with one read in a request are the same
run. The guest that never reads in a field leaves the wait unarmed and
ends with `budget_exhausted`. Unit tests feed the route state machine
none, one, two and three reads in a request: fields stepped over, marks
that the last request steps over, a loop, the end, late reads on either
controller and none at or past the end, `max` in requests, segments of
both kinds in one route, each refusal, and routes without the line under
any reads. A stepped-over mark has no rendered test.

## nemu64-test baseline

The pinned [nemu64-test](https://github.com/thelemmy/nemu64-test) ROM runs
as one `cartridge run` session with the Expansion Pak, an IS-Viewer and the
renderer. Start the [conformance runner](../conformance/nemu64-test/README.md)
with the unmodified ROM source. Without a summary it keeps the report and
refuses to attribute a skip. A separate [diagnostic walk](../conformance/nemu64-test/README.md#diagnose-a-guest-stop)
uses the optional hook to synchronize progress, skip blocked tests and
rebuild until the ROM finishes. The tracked `baseline.json` lists every test as `pass`,
`fail` or `blocked`, with the stop for each blocked test. The expectations
come from the ROM, not from Pinch64. The walk needs the ROM's own toolchain
and a Vulkan device, so CI does not run it. A PR that changes a listed result
refreshes the file and explains the change.

M5-01 and M2-07 own the runner reliability follow-up identified in the
[December 9 audit](audits/2026-12-09-roadmap.md#qualification-and-agent-workflow).
The walker bounds build and emulator processes, rejects a repeated skipped
test, and keeps the latest readable ROM output. See the runner guide for
host timeout controls and process cleanup scope. Keep host failures separate
from guest stops and field budget exhaustion. Recurring reports still need
the tested Pinch64 source and binary, fixture, patch and skips, and actual
host, backend and device scope. Retain the original identity of historical
baselines. CI runs parser and runner tests without the full ROM walk.

## Decompilation-assisted diagnostics

1. Reproduce on an exact normalized image with declared boot hardware, region,
   input, save state, rendering capability and requested/actual execution path.
   Use [headless field runs](#headless-cartridge-field-runs) or the
   [desktop cartridge replay](../crates/pinch64-desktop/README.md#cartridges)
   to bracket the first broken frame, event, or unsupported boundary. Use a
   bounded [case trace](../cases/README.md) on a reduced case. Field reports do
   not provide an instruction-by-instruction retail trace.
2. At that boundary, inspect guest registers, memory, event order and actual
   instruction words in the relevant address space. Associate a PC with a symbol
   only after confirming the image and mapping. Match an overlay to its loaded
   extent and generation. Use `cartridge boot --symbols`, `readelf -Ws`,
   `nm` or `addr2line` on a local matching ELF when available. Keep raw PCs, timing and effects available.
   A nonmatching decompilation or native port can suggest intent. Check the
   original instructions and bus effects before using it to explain the run.
3. Identify the earliest wrong observation that would change the game path.
   For example, compare the accessory packet, reply flags and data CRC before
   debugging the later retry loop. A driver call or symbol helps pose the
   question. Hardware measurements, documented behavior and independent probes
   establish expectations. Use matched trace windows to distinguish CPU effects,
   DMA publication, IRQ order and a read waiting for stale data or output.
4. Reduce to a first-party or cleared fixture where practical. Record the exact
   trigger, independent expected values, relevant guest times, the known limits,
   and one control that would catch an overbroad fix. Fix the shared behavior.
   Rerun the original scenario and the reduced case with the applicable
   backends, comparing precise exits and canonical state as well as output.
   Keep private ROMs, saves, maps and raw retail dumps out of shared evidence.

When a real unresolved case motivates an importer, capture what the raw trace
and ordinary tools can localize before consulting the proposed map. Keep the
same image, inputs and divergence target. Then record what validated annotation
resolved, false or ambiguous labels, time spent obtaining and checking it, and
time to an independently checked divergence or focused reproducer. Raw-first
notes show what changed in one investigation. Compare independent, matched
investigations when claiming a time savings that could otherwise reflect prior
knowledge or order effects. Keep a useful annotation method if the evidence
supports it. Defer an importer if ordinary diagnostics suffice. This evaluation
can use the existing work package and tools when a case arises.

### Worked annotation with the existing diagnostic

Use the [M1 fixture](../cases/m1-input-video-audio/README.md) to exercise the
same source-to-trace workflow without a private ROM. Run from the repo root in
an isolated working session. The trace and label can be read manually or with
`jq`.

```bash
cargo run --locked -p pinch64-headless -- case run --format json --trace-budget 4 \
  cases/m1-input-video-audio/case.json > m1.trace.json
jq '.cases[0] | {outcome, backend, trace, completion}' m1.trace.json
sha256sum cases/m1-input-video-audio/program.bin
od -An -v -t x1 -N 16 cases/m1-input-video-audio/program.bin
```

The committed 664-byte fixture has SHA-256
`7666cb24626b25b80eff4ce7c6c172fe33a4c1d123d295f0fa9076ddb6f53040`.
Its declared KSEG1 load base maps `0xFFFFFFFFA0001000` to file offset zero,
where `3c11a440` implements the first LUI at `start` in the checked-in source.
The next three words match the next three setup instructions. The reported
completion PC `0xFFFFFFFFA0001288` maps to `done`. This is an annotation check
on a mapped fixture, without a general symbol importer. For a later window use
`--trace-from-retired` with the existing trace budget. Counts may change when
the timing model changes. Keep normal comparisons and completion independent
of the annotation.

## Shared execution and native qualification

[D29](DECISIONS.md#d29-delivery-boundaries) and [D30](DECISIONS.md#d30-delivery-boundaries)
extend the existing M3/M5/M6 evidence owners. Use the current case,
trace, comparison and session machinery for the capability being introduced.
The following are planned acceptance cases, not implemented-coverage claims or
a new permanent game/host matrix. Run reference and IR variants where supported;
native acceptance additionally requires actual generated code or substitutions
to execute. Earlier useful evidence can merge while native qualification remains
incomplete.

The exact observation and ordinary-continuation cases below qualify shared-machine
claims. A D30 separate runtime uses the [prepared gameplay and transfer cases](#prepared-native-gameplay-and-transfer)
for its declared behavior. Preserve applicable shared invariants, but do not
require identical internal state across different contracts or use that distinction
to excuse a mismatch within an equivalence claim.

| Case | Required observation |
| --- | --- |
| Mixed arithmetic, memory and control flow | A useful compiled region runs; precise faults, mode changes, exits and ordinary fallback preserve independently specified effects. Report generated work and guard/reconstruction cost. |
| DMA between two uncached reads | A first read's modeled stall permits DMA to change the memory before the second read, including with CPU interrupts disabled. Check both values, intermediate transfer/RSP state and continuation. Computing both reads before advancing time must fail the case. |
| Event or requested stop inside a region | Stop at each exposed boundary with required guest state and pending effects. Resume without missing or duplicating committed work; cover the relevant fault, debug/budget and device observations. |
| Overlays and instruction visibility | Reuse the same virtual address for different loaded code, change code through CPU/DMA writes, and exercise relevant aliases/cache operations. Dispatch follows the modeled instruction view and active load lifetime. |
| Publication, links and restore | Invalidation or restore cannot enter retired code through an old direct link or publish an obsolete worker result. Restore a claimed compatible snapshot and continue with native artifacts and substitutions disabled. |
| Optional program information | Absent, stale, overlapping, malformed and wrong-revision data cannot authorize invalid execution. Changed bytes and unsupported relocations are rejected at the applicable boundary; unseen indirect targets retain ordinary dispatch. |
| Recognition and native equivalents | Use the same implementation in independently linked programs and a withheld example. Deliberately similar incompatible code is rejected; correct identification alone does not qualify replacement behavior. |

Specify expected intermediate observations independently of the common scheduler
or lowering. Reference/IR/native agreement can reproduce a shared timing defect.
Use an independently authored case or relevant hardware/comparator evidence for
the actual disputed behavior. Select a negative control that exposes the new
risk, such as a changed instruction, deadline inside the region or incompatible
artifact. Record the execution-contract version; retire affected assumptions and
derived artifacts when the timing or visibility model changes.

### Whole-game execution qualification

Use the [G0–G5 capability definitions](EXECUTION_STRATEGY.md#capability-levels)
and [validation corpus](EXECUTION_STRATEGY.md#validation-corpus) for D29's
long-term objective. Qualify each strategy and meaningful combination at its
actual machine, host and workload boundary. These add no beta gate or automatic
recurring matrix. Record exact original/effective content, core/contract version,
compiler/flags, executable digest, host and relevant renderer/settings. A source
build, native entry or high coverage percentage is not whole-game acceptance.

| Dimension | Required evidence for a claim that depends on it |
| --- | --- |
| CPU coverage | Successfully retired guest work attributed to generated and ordinary execution, with the measurement interval and denominator. Zero-retirement native entries add no coverage. Current `reference_retired` includes optimized ordinary work, not just interpreter calls. |
| RSP coverage | Separate retired/issued-work definition, scalar/vector scope, IMEM identities and actual accelerated work. CPU statistics establish none of these. Unavailable measurements remain unavailable, never an inferred zero or CPU-derived percentage. |
| Fallback and helpers | Preserve admission/refusal reasons and frequency; measure attributed cost separately when making a bottleneck claim. Current native refusal counters do not partition ordinary retirements or measure fallback time. Identify helper work when the implementation can attribute it. |
| Guest and hardware effects | Exact applicable state, memory, audio/video, save, exception and event observations, including meaningful intermediate boundaries. Use independent hardware/specification/authored expectations; common semantic lowering alone can reproduce the same defect in every engine. |
| Determinism and transitions | Repeat declared scenarios and switch at supported stops/events, delay-slot/exception boundaries and compatible restores. Restore with generated artifacts and substitutions disabled. Reject stale worker results and direct links; do not imply cross-build state compatibility beyond D31. |
| Compilation and startup | Separate analysis, demand compilation, optional preparation, loading/validation and waiting. Measure time to usable output and first-use stalls. Name process-cold, knowledge-cache and native-artifact-cache state; a new process alone does not prove all caches cold. |
| Sustained performance and fast-forward | Compare equivalent guest work and nominal guest-time progress with paced/unpaced mode explicit. Record steady throughput and available headroom separately from VI/game/presented frame rates. Short headless runs do not establish complete-game speed. |
| Player costs | Frame-time tails, audio continuity, latency and foreground contention under the applicable M4/M5 budgets. Measure CPU, peak/steady memory, artifact size and storage bounds; report power/energy only with an available identified measurement method. |
| Portability | Scope actual native execution, ABI/code publication, denied executable memory and cache synchronization by OS/architecture. A cross-build does not qualify the host. No-JIT claims must exercise the compiler-disabled path and applicable platform loading rules. |
| Generality | Freeze a shared implementation before a withheld engine/mechanism, test variants and changed code, and record additional manual work. A related-engine pair is useful transfer evidence but does not establish library-wide automation. |

For comparative execution within the same machine contract, the [benchmark runner](../tools/bench/README.md#compare-cpu-execution-strategies)
preserves exact guest observations while retaining validated per-run engine
measurements separately. Its CPU native fraction is
`native_retired / (native_retired + reference_retired)` when available and nonzero
in the denominator. An absent report or zero denominator is unavailable. Keep
raw counters paired with wall samples. Native/ordinary attribution may differ,
but their total must agree across all available native samples for the same
guest work. Compile timing or admission-counter differences cannot substitute
for or erase a guest mismatch. Unknown execution schemas must be
reviewed before being excluded from comparison. The reference CPU still
has no independent retirement total. The [RSP comparison](../tools/bench/README.md#compare-rsp-execution)
checks successful issue totals across all measured samples, including
reference CPU runs. It aggregates across IMEM contents. A claim about
particular microcode still needs its identity and a matching interval.

G4 requires runtime compilation actually disabled, with the missing-code policy
exercised. It may retain interpretation. A [stopped CPU interval](#measure-a-native-cpu-interval)
tests this condition for one engine and part of one session. G5 additionally needs an explicit
reachable-code/transform/indirect-flow closure argument for admitted content and
enforced assumptions; finite traces, a completed campaign or 100% observed native
coverage are insufficient. Native routine/service substitution has separate D30
effects and continuation acceptance even when all CPU instructions are compiled.

Declare the useful improvement and acceptable costs before adopting an optional
technique. Compare the best qualified ordinary implementation, include failed
controls and regressions, and retain an adopt/narrow/defer/reject result. Do not
set an arbitrary universal native-coverage target or silently raise existing
player budgets to make a proposed backend pass.

### Prepared native gameplay and transfer

For current headless research see the [December 23 status](IMPLEMENTATION_PLAN.md#december-23-status).
[D33](DECISIONS.md#d33-delivery-boundaries) closed E20 as superseded, not as passed.
The following evidence rules remain relevant to adoption. E20 used the
[original #3/#4 delivery checkpoints](IMPLEMENTATION_PLAN.md#prepared-native-gameplay-and-transfer)
and [declared runtime ownership](ARCHITECTURE.md#prepared-native-runtime). Consume
E17/E18 results where applicable; their completion, a faster production JIT,
persistent caching and whole-M5 closure are not entry gates. This is experimental
qualification, not approval to ship another runtime or expand beta scope.

Before implementation, reproduce the current default interpreter/player baseline,
choose the exact first-game route and a materially different second workload,
then declare numerical route-level success and stop criteria, a finite work budget,
and admitted behavior. Existing native CPU measurements are secondary comparisons;
paraLLEl-RDP is a renderer, not the CPU baseline. Reuse existing tools where their
observations match the contract. Preserve the existing exact-machine state/report
comparators and their failure conditions. A separate declared-route evidence
adapter must specify game outcomes, timing, input, progress, audio and targeted
semantic cases independently. Different live layouts do not relax an equivalence
claim or justify turning off mismatches in the ordinary comparator.

| Question | Evidence required for the prepared-runtime proof |
| --- | --- |
| Useful native gameplay | Complete a bounded interactive objective with intended game progression and the route's required video/audio. Identify generated CPU work, native service work and interpretation separately; report RSP execution independently. Boot, displayed frames and high native coverage alone do not close the proof. |
| Incomplete coverage | Exercise translated code entering an unprepared path and returning inside the declared runtime without lost or repeated effects. Cover relevant indirect targets, loaded code, service/device operations, callbacks and visibility/lifetime assumptions. CPU interpretation alone does not supply missing service semantics. A narrower supported route is a narrower result; it cannot stand in for hybrid fallback. |
| Lifecycle and progress | Demonstrate input, stop, relaunch and actual ordinary save/reload, preserving originals. Record pause/reset/failure behavior, pending operations and callbacks. Ordinary save compatibility does not establish checkpoint or mid-session cross-runtime transfer. |
| Preparation and cost | Record original-ROM analysis, imported/shipped exact-revision facts, execution-learned facts, manual descriptions and behavioral patches. Measure preparation, time to first playable state, first session, repeat launch, invalidation/rebuild, peak/steady memory and artifact size. Exercise cancellation and rejected/failed publication without damaging content, saves or prior usable preparation. Identify exactly what is reused; in-memory preparation does not prove cross-launch persistence, and the player path must not require an installed compiler or per-game build project. |
| Practical benefit | Use repeated paired routes sufficient to resolve the declared gain. Include sustained progression, CPU headroom, frame-time tails, audio continuity and fallback cost, with paced/unpaced mode explicit. At a 1× cap, lower CPU use or fewer stalls can be the benefit. Longer preparation must repay its cost through an identified outcome; retain failed controls and remaining limits. |

An existing prepared title is a useful integration control. Its imported facts
do not establish automatic discovery. Freeze the runtime, translator modifications,
integration bridge, generic recognizers, preparation implementation and reusable
continuation machinery before the different-engine or service-pattern workload.
Declare which per-game knowledge inputs may change through the existing interface.
Record common code reused unchanged, automatically discovered and learned facts,
imported/shipped facts, manual data/adapters and behavioral patches separately,
including acquisition, validation and maintenance effort. Reconstruction adapters
or call-site descriptions count even when encoded as data. A runtime fork or
title-specific behavior cannot silently count as generic transfer. A shared-code
change fails the original frozen trial; retain the result and use a fresh holdout
after any justified repair.

Exercise missing or wrong-revision knowledge, changed bytes and loaded-instance
validity where relevant. Runtime reuse and automatic preparation have separate
outcomes. Record adopt, adapt, narrow or reject before product integration. A
second successful workload supports continuation, not library-wide compatibility.
Snapshots, replay, rewind, netplay, achievements, Android and libretro require
their own qualification when claimed. Define their state/resumption implications
early without requiring all feature implementations for the initial proof.

#### Native continuation before adoption

After first useful gameplay and before the frozen transfer trial, add one bounded
capture, destroy/recreate and resume demonstration. This establishes architectural
feasibility before substantial production commitment; it is not a full snapshot,
rewind or netplay product gate or a prerequisite for the first gameplay route.
Declare a reachable capture boundary, admitted runtime state and unsupported cases.
Use the same build and a runtime-specific payload if appropriate; ordinary-machine
conversion, cross-build compatibility and every-instruction capture are separate
claims.

The demonstration must include pending work or a callback and the existing
native/unprepared/native transition. Destroy and recreate the execution objects
whose hidden state is under test, including native call chains or guest host
threads where present; keeping those objects alive does not test reconstruction.
Continue to independently specified input, service/event, progress and output
observations. Retire or isolate old-generation workers, callbacks and submitted
device work so none can mutate restored memory. Show that committed save effects,
audio delivery and renderer effects are neither repeated nor lost at the declared
boundary, and identify any unrepresented host output or unavailable capture windows.
Pausing live threads or choosing an empty scene alone does not establish this claim.

Measure the ongoing instrumentation cost, time to reach the boundary, capture,
reconstruction and resume cost, payload/resources and visible interruption. Include
a busy admitted case so a safe point that exists in principle is not presented as
available at a useful latency. A short replay/event-sequence probe with varied host
pacing can test a claimed deterministic continuation: record the supplied events,
comparison scope and first divergence. It establishes only that bounded contract,
not whole-runtime determinism, rollback latency or cross-host reproducibility.

Carry the reusable continuation machinery into the frozen holdout when it supports
the adoption/transfer claim; record game-specific adaptations and limitations under
the same accounting above. The adoption decision includes remaining state and
feature gaps, upkeep of runtime/compiler forks and the paths to retain, converge
or retire. Advanced features still need their own complete qualification.

### Bounded generated native comparison

M3-02/#2 and M5-01/#38 evaluate one already-supported native-region family using
the existing case and report machinery. Vary operands, aliases, branch outcomes
and relevant memory/event exits within that family's contract. Keep CPU and RSP
semantics distinct; this pilot does not require a general fuzzer or every opcode.

- Preserve the seed, exact guest inputs and initial state, effective configuration,
  build and execution-contract identity so a result can be replayed.
- Require actual generated execution and record native coverage, fallback and
  unsupported cases. Selecting the native engine alone is insufficient.
- Compare relevant intermediate effects, precise exits and continuation, not only
  final registers. Use the independent expectations above for the disputed
  behavior; shared reference/IR/native agreement is not hardware proof.
- Demonstrate useful additional coverage or a plausible defective control where
  practical. Keep useful reduced failures as compact regressions; add dedicated
  shrinking machinery only if demonstrated debugging needs justify it.
- Report the generator's reach, execution cost and maintenance burden, then retain,
  narrow, defer or reject it. A pilot disposition creates no new beta gate.

The first pilot (#938) covered halfword copies. The CPU block engine is the
second family. `generated_hot_blocks_match_stepped_execution_at_short_requests_and_event_cuts`
draws 48 fixed-seed loop bodies from the decoder's accepted families:
- ALU and checked arithmetic, word products and HI/LO reads.
- Loads and stores of every width including LWL/LWR, through a cached view and
  an overlapping uncached view.
- Forward and likely branches, including BC1.
- COP1 arithmetic, conversion, comparison, GPR and FCSR moves, loads and stores.
  Half the cases clear FR. Then doubleword compares, the one form the reference
  refuses, use even sources. Other odd registers take the FR=0 resolution.
  FPRs and the FCSR rounding mode, flush bit and rare enables are random.
- In 40% of cases, a Count or Status read or a refused word.

A small handler resumes after a trap, also from a branch slot. After warmup past
the block threshold, the test compares stepped integer IR over 40 short requests
and event cuts. Each cut checks the run report, PC, time, GPRs, HI/LO,
exception registers, FPRs, FCSR, the data window and the D-cache. The state
digest is checked every eighth cut and at the end. At least three quarters of the
cases must compile a block beyond any loop region and retire generated work
after warmup. Every fourth cut starts after a host writeback and invalidation
of the whole D-cache in both machines, so accesses miss inside blocks too.
Half the cases must fill a line in generated code after warmup. Charging no
fill clocks, leaving a final fill's clocks out of the next issue's wait, or
timing a fill without earlier COP1 waits fails this test.

Discovery and the oracle share integer IR lowering. Blocks also call the shared
COP1 operations. The comparison checks their plumbing, timing and exits, and the
fast arithmetic paths that blocks take against the general ones that stepping
takes. It is not evidence about floating-point hardware.

`generated_mapped_loops_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 more cases of the same bodies from TLB-mapped code. A trampoline in KSEG0
enters the loop at a user address. Some loops start near the end of an even page
and continue in an odd page at an unrelated frame. s0 and s1 reach the window
through two more pairs. Each pair is global, matches the current ASID or misses.
It can be invalid, clean or uncached, and its window page can be even or odd.
s1 starts at the same byte as s0 or 0x40 after it. The handler also serves the
refill vector. This family compares the resident path's translation,
permission and cache choices with stepping. Native blocks also compile mapped
code and serve its mapped loads and stores, so at least half of the cases must
compile a block and run generated code after warmup, and a third must serve a
load or store there, and a third must fill a line there.
Test-only counters see resident runs that start at a mapped PC and loads and
stores that the resident path serves at mapped addresses. After warmup, at least
three quarters of the cases must retire mapped code there and half must serve
mapped data there. The resident path never fills a mapped D-cache line. It only
hits lines that stepping filled.

`generated_timer_interrupts_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 KSEG0 cases with IE and the timer line enabled. Compare starts 50 to 800
Count increments ahead. The handler sets it that far past the Count it reads,
and other exceptions still skip their word. Interrupts are delivered between
steps, so timer ticks fall within spans that block, region and resident runs
would otherwise cover, and each run's deadline must stop before the tick. At
least three quarters of the cases must take an interrupt after warmup, and half
must take one where a request that ran block or region code ends. Two thirds must
compile a block and run generated code after warmup, because frequent
interrupts keep some heads below the threshold. Deliberate defects in the block,
region and resident deadlines fail this test.

`generated_status_changes_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 KSEG0 cases whose body flips FR, CU1 or both with `xor` and
`mtc0 Status` at a generated position. Blocks compiled under one setting then
run under the other, and resident runs, which end at the MTC0, start under
both. With CU1 clear, COP1 words and BC1 trap to the handler. When FR flips,
doubleword compares use even sources. Two thirds of the cases must end cuts
after warmup under both settings of the flipped bit. An eighth must run
generated code in cuts that start and end under each setting. Three quarters
must compile a block and run generated code after warmup. Dropping the CU1
check at block entry or in either resident COP1 path fails this test, and so
does a block that keeps the FR setting it was compiled under. The generated bodies don't reach a guard prefix
with CU1 clear. An authored fallthrough case covers that choice.

The other families never compile a loop region: `decode_loop` accepts only
straight integer bodies and recognized idioms, and their bodies draw words
it refuses, such as COP1, checked arithmetic, other widths and a second base.
`generated_loop_regions_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 KSEG0 cases drawn for that decoder: unchecked integer work, including
the backedge slot, word products and HI/LO reads, and signed word loads and
stores through s0 within one 16-byte span. In a quarter of the cases s0
starts one to three words into its line, so the span can cross into the next
line. The region's data guard must then refuse every entry, and repeating
blocks run the loop instead. Blocks also count iterations, so test-only
counters in `native.rs` record region iterations and those of regions that
access one cached line. At least three quarters of the cases must compile a
loop region by the end of warmup, two thirds must complete region iterations
after it, and half must complete them through a cached line. Dropping the
line-span check fails this test, through the native layer's span assertion,
and no other test. Refusing every one-line region and dropping the region's
internal wait also fail it. Not caught here: a region store that leaves its
line clean, because stepping has already dirtied the line during warmup, and
the wait carried from the last operation into the next iteration. The idiom
regions (streams, fills, scans, lookups and cache walks) keep their authored
tests.

`generated_split_blocks_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 KSEG0 cases whose hot block counts passes in s2 and branches early on
`s2 & mask` for a mask of 3, 7 or 15. The taken side still runs on too few passes
to be warm when the block compiles. For `beq` the block guards the branch and
compiles that side as an alternate span. A tenth of the cases draw `beql`, which
ends the block instead. Both sides draw straight words, with either one the
longer, and leave through a shared tail that returns to the head through s4. A
direct branch back would join the tail to the head as one repeating block, which
keeps no alternate. An alternate runs only in a request long enough for the
whole block, so this family draws cuts of fewer than 240 instructions. Three
quarters of the cases must compile a block and run generated code after warmup.
Two thirds must leave a block from its alternate span after warmup, counted by
the test-only `ALTERNATE_EXITS` in `native.rs`. Checking the full-run budget
against the main span instead of the longest exit, or the full-run ticks
against the main span's exit, fails this test and no other. Shifting each
alternate's exit positions by one span fails it and several authored tests.

`generated_functions_match_stepped_execution_at_short_requests_and_event_cuts`
runs 48 KSEG0 cases whose head calls a small generated function and returns
through s4. The function is a tree of pieces nested at most two deep:
- straight integer, memory and product words;
- diamonds on `andi s3, counter, mask` with `beq`, `bne`, `beql` or `bnel`
  whose sides merge after `b join`;
- counted loops of one to four passes closed by `bne` or `bnel`.

A function ends with `jr ra`. Diamonds test s2, which counts calls, or the
innermost loop counter. Bodies draw no COP1 words, because blocks that rejoin
planned words hold none. Warmup scales with the longest pass through the
function, loops included, so call heads also reach the block threshold. Cuts
are shorter than 240 instructions, as for split blocks. Three quarters of the
cases must compile a block, run generated code after warmup and enter blocks
with rejoining spans. Two thirds must have a run that retired more than its
static count, through a rejoined loop pass or a merge from a diamond's
longer side. Annulled likely slots only subtract. The test-only
`REJOIN_ENTRIES` and `COUNTED_REJOINS` in `native.rs` count both. Rejoining a
word whose interlock producer differs from the main route's, which drops the
producer check in `rejoin_at`, fails this test and no other. A guard boundary
shifted past 64 bits, for a guard near the end of a 64-word main path, fails
it and other tests.

The generated cases miss a wait at a rejoin. Run
`cargo test --locked -p pinch64-core --features native-cpu --lib rejoined_fill`
for two authored paths. A byte load in the alternate branch's slot fills a
line. If the first word after the rejoin is an uncached LW, the block must
leave all 41 clocks of that isolated fill pending. Ignoring rejoined routes
in `Fill::owed` fails this case. Rejoining one word earlier lets an ADDIU pay
the wait before the same LW refuses. Carrying the wait past the ADDIU fails
the second case. Both paths must run generated code, change the retirement
count at the rejoin and agree with reference and integer IR through the retry.
The first also checks events one tick into the wait and at its end, with a
restore from bytes between them.

`a_mapped_block_follows_a_tlb_remap_and_an_asid_change` runs one mapped loop
that crosses from an even page into an odd page, under native, reference and
stepped execution, and compares every request. After the loop's block runs,
three changes are installed without touching the I-cache: a different ASID, the
odd page's frame marked uncached, and the odd page alone moved to another frame.
A direct entry attempt must refuse the block each time and leave the machine
unchanged. The loop then runs natively again with the other frame's words. A
later guest fetch under the wrong ASID takes one refill exception, whose handler
restores the ASID. Recording an I-cache view for mapped blocks, or refusing
mapped entry PCs, fails this test.
`a_joined_mapped_tail_follows_a_remap_of_its_page` repeats the changes for a
block whose taken path joins a tail at the start of the odd page, so that only
the joined span moves. Skipping the live check of that span fails it.
`a_kseg3_block_follows_a_tlb_remap_and_an_asid_change` repeats both tests with
the pair mapped in KSEG3. Refusing kernel-mapped entry PCs fails it.
`discovery_stops_at_the_top_of_the_user_segment` compiles the last line below
`0x8000_0000` and compares one native entry with the reference. Computing the
block offset before reading the word fails it with a debug overflow. Its
successor PC pins the reference's choice; hardware behavior past the segment is
unpredictable.
`discovery_stops_below_the_last_page_of_kseg3` compiles the line below KSEG3's
last page while that page's first line is resident too. The block must stop
before the page. Reading words past the entry's segment, or admitting the last
page, fails it.
`a_mapped_block_reads_kseg0_data_through_the_cache_only_while_k0_is_cached`
runs a mapped loop that loads a KSEG0 word. After RAM changes behind the
resident D-cache line and Config K0 becomes uncached, every engine must read
the new word. Without the K0 check on block data accesses, the block reads the
stale line. `a_mapped_block_stores_kseg0_data_through_the_cache_only_while_k0_is_cached`
does the same for a store, which must then reach RAM with uncached timing.
`a_mapped_block_loads_through_a_remapped_data_page` runs a mapped loop that
loads through a mapped data page, then maps the page to another frame between
requests. Blocks must serve the loads before and after, and every engine must
read the new frame. The data entry then moves to another ASID while its line
stays resident: a direct block entry may run only the word before the load, and
every guest load takes a refill. Refusing mapped data addresses fails it, and
so does a data translation that ignores the ASID.

`block_misses_fill_lines_with_the_stepping_clocks` runs three KSEG0 loops that
miss on every pass, natively and by reference, and compares the run report,
time, stall state and state digest after requests that end at each position of
a pass. Loads walk twice the D-cache, and stores go to the indices of later
loads, so loads replace clean and dirty lines. One loop loads a byte in its
final slot, whose fill stays owed when a request ends after it. Another puts an
SW to a resident line right after a missing LW, which blocks must refuse.
Dropping that refusal, timing every pass as the first, or charging earlier fills
late fails it, as does charging a final fill at once.
`block_fills_stop_before_a_video_read` runs a load walk during an active 16-bit
scanout. Letting a fill issue after a VI read has fallen due fails it, because
the run applies that read to the RDRAM rows only at its end.
`block_fills_inside_an_alternate_span` puts a missing load first on a guard's
cold side, which a block holds as an alternate span, and compares the same
way; passing word indexes instead of exit positions to the handler fails it.
`native_fills_outside_deferred_rdp_output_proceed` runs a missing-load loop
while a draw's output is deferred. Lines outside the draw's footprint fill in
native blocks and, without a stop, in the reference's resident run; refusing
every fill while output is deferred fails it on either path. Run up to the
draw's color page, native, reference and stepping stop at the same load for
the output; skipping the footprint check fails it.
`native_fill_stops_for_deferred_output_on_a_dirty_victim` dirties the color line
before the draw, then walks a hot block, and separately a resident run, up to a
line that evicts it. Both stop for the output at that load, as stepping does,
after filling the lines below it; dropping the victim's check fails it.
`native_hot_branch_runs_either_side_to_its_own_backedge` and
`native_alternate_keeps_cop1_waits_across_the_guard_and_at_its_exit` cover
alternate runs, budget cuts at the guard and COP1 waits across it. The SW victim
refusal is untested. It matters when the SW is a slot or the last word, whose
successor can lie outside the block and the I-cache. Within a block, the
successor's line is resident, so stepping's fetch there changes nothing. Tests
of refused transfers in other files keep a cold line cold with a test-only
switch.

Out of scope in the generated families: ASID or mapping changes during a run,
mapped accesses at EXL or ERL, user, supervisor and 64-bit addressing, page
sizes other than 4 KiB, multiple matches and TLB shutdown, RCP and software
interrupts, interrupt-enable changes inside a loop, FPRs 16 to 31 as operands,
and self-modifying code. For
a longer replay of every family, run the ignored
`generated_hot_blocks_match_stepped_execution_on_many_cases` with
`PINCH64_CPU_BLOCK_CASES` and `PINCH64_CPU_BLOCK_SEED`.

### Opt-in Cranelift CPU diagnostic

Use [headless setup](DEVELOPMENT.md#bootstrap-and-build-inputs), Python 3, and a
host with executable-memory support. The public compute image needs no renderer.

```sh
cargo build --locked --release -p pinch64-headless --features native-cpu
bench_dir=$(mktemp -d)
python3 -I tools/bench/roms.py "$bench_dir"
for engine in reference integer-ir native; do
  ./target/release/pinch64 cartridge boot "$bench_dir/compute.z64" \
    --instruction-budget 10000000 --engine "$engine" --format json
done
cargo test --locked -p pinch64-core --features native-cpu --lib reference::native::tests
```

Compare `pc`, `retired`, `stop_reason`, and `state_digest` across the boot
reports. The bounded run is expected to end at the instruction budget.
For the native compute run, require `execution.entries` to exceed
`execution.zero_retirement_entries` and require positive
`execution.native_retired`. Inspect `execution.reference_retired` and
`execution.fallback` for ordinary execution outside generated code.
An immediate return to the branch for replay counts as a zero-retirement entry.
A side exit can commit a prefix even with zero complete iterations. Compiled
bytes or an engine selection alone do not establish native execution.
The focused fixtures also check explicit intermediate registers, memory and
retirement counts, delayed branch continuation, timer exception state, changed
instructions, active SP DMA, CPU-clocked RSP effects and continuation after
restore with ordinary execution.

The [hot block tests](../crates/pinch64-core/src/reference/native_tests/hot_block.rs)
cover straight-line code selected after an ordinary branch slot or a multi-clock
stall. Use the [ring workload](../tools/bench/README.md) for load-dependent
addresses. Check generated retirements and transfers separately from loop
iterations. Block entries can publish a complete prefix without executing a
backedge. At a refused transfer, compare the PC, registers, dirty bytes, elapsed
clocks and outstanding interlock with stepping. The refused transfer is still
due. After a successful store, the next cached load must see the new value.
For [long blocks](../crates/pinch64-core/src/reference/native_tests/long_block.rs),
compare a full fallthrough with a taken exit and events at the slot and
its successor. Check that stepping completes the event tick. Change the
last visible word, stop just before it and check that the next full entry
rejects stale code. Use
`ring-unrolled` to measure four dependent visits in one backedge pass.
Exercise signed and unsigned widths, reads into register zero, watchpoints,
changed and missing instructions, exception delivery, DMA and exact deadline
edges. A branch back to DIVU isolates discovery after its 36 wait clocks.
Split that wait with an event, restore and check that the generated successor
runs only after paying the remaining 19 clocks.
Exhaust the block budget before and after training that site. Check ordinary
execution in the cold case and continued generated retirement in the warm
case. Active DMA on a prepared entry must count an observation refusal.

Exercise instruction checks with equal cache copies that later diverge
and with a serialized round trip. Check fills, tag changes, invalidation
and rollback. A modified slot on the next line can leave a shorter prefix
valid. The next full entry must still reject the old block. Switch KSEG0
to uncached before retrying a declined loop, then replace its checked
addition with an ordinary word addition and require generated retirement.
After compiling a call, request a stop inside the callee while the caller
remains resident. Compare the exact stop and state with stepping.

The [COP0 tests](../crates/pinch64-core/src/reference/native_tests/hot_cop0.rs)
check live MFC0 Status values, including a slot whose successor interlocks.
Count can start a block. Check its phase, sign and wrap on repeated passes,
stopping before Compare. Leave a surviving interlocked destination to
ordinary execution and restore it between issue and writeback. The
[`clock` workload](../tools/bench/README.md) publishes the expected
Count interval and Status mask.

Run `cargo test --locked -p pinch64-core --lib count_refill::` and
repeat with `--features native-cpu`. For the [CTR1 hot word store](https://github.com/rcombs/Accu64/blob/8099593ea067c76bcd0ee2c6c8698fc68bd07abf/src/count_target_refill.c#L245-L260)
check the stored word, later copy and closing stamp in both Count halves.
Cut on each side of the wait and restore across wrap. Check a gap and a
miss separately. Verify the load after SW uses the retained base for its
port wait. Repeat mode must still refuse the store without delaying the
read. The native COP0 and timed poll tests must decline the adjacent
store before they can lose the pending register update.

Use `enable` to check both Status sums across repeated IE changes.
Verify a full-width source in the write latch and reject changes to
masks, mode or register layout before either effect. Assert the exact
exit before exposing a pending software, RCP or timer interrupt, then
check delivery after the ordinary write, wait and one successor. Exercise
an annulled slot, a refused slot and a snapshot with a write clock
outstanding.

Run `cargo test --locked -p pinch64-core --lib unmask::` and repeat with
`--features native-cpu`. Compare the [pending MI.SP control](https://github.com/rcombs/Accu64/blob/3aba06e2173b5bddb12b716178bccd17b81b027b/docs/qualification/rsp-execution.md#L2205-L2250)
at a warm line boundary with the long-pending ERET return. For MTC0
Cause, clear the software request immediately and after one NOP. Check
the marker, exception PC and BD, including a branch before interrupt
entry. Cut at each tick and restore during a cold Count refill and a
held DMEM load (`boot::tests::sp_dmem_read`). For a backedge that unmasks
SP in the slot, let the RSP withdraw its request while the target LW
waits. Compare the uninterrupted native and single-step runs. The LW
must retire once even if its result makes the same lookup eligible for
native execution. Keep the separate case of Compare becoming pending
during the write stall.

Test a working-set change after the budget fills. A productive block must
survive a second-chance scan. A guard that retires nothing must not pin it.
After replacement require generated work in the new loop and compare the
whole state with stepping. Check that occasional colliding PCs neither erase
a dominant warmup nor inherit its visits. Use the
[`phases` workload](../tools/bench/README.md) for a late coverage and
compilation cost comparison without a simulated budget limit.

The [backend tests](../crates/pinch64-native/src/block.rs) also refuse
each transfer in turn and check which registers and handler calls are visible.

The [checked arithmetic tests](../crates/pinch64-core/src/reference/native_tests/hot_checked.rs)
exercise word and doubleword limits, including noncanonical upper halves
and discarded results. Check the exact prefix before overflow, any pending
load, and the branch decision after multiple passes. Restore and retry the
fault in ordinary execution. Check Cause, EPC and unchanged registers.
An annulled slot must never raise the exception. The
[`checked` workload](../tools/bench/README.md) has a hand-derived 64-bit
result for the nonfaulting path.

The [doubleword tests](../crates/pinch64-core/src/reference/native_tests/hot_doubleword.rs)
load a high-bit value and all ones, then check dirty cache bytes, unchanged
backing memory and load and store interlocks. Refuse an SD in a taken slot,
restore before retry and check both a cold fill and a misaligned store fault.
Use the ring64 workload to distinguish generated LD and SD from word traffic.

The [word merge tests](../crates/pinch64-core/src/reference/native_tests/hot_merge.rs)
check all LWL and LWR byte offsets against dirty cached bytes. Verify the
upper register bits and a forwarded pair with an immediate consumer.
A cold or watched slot must leave the load pending for precise retry,
including after restore.

The [word-product block tests](../crates/pinch64-core/src/reference/native_tests/hot_product.rs)
follow a chain whose next address comes from LO. Check both halves after
a watched load on a later iteration, signed inputs wider than one word
and a write to register zero. A multiply in the slot or before a refused
transfer must leave the exact four wait clocks pending. Resume from a
snapshot through ordinary execution. The [direct call tests](../crates/pinch64-core/src/reference/native_tests/direct_call.rs)
also square the newly written link in the slot. Check the independently
derived weight and address totals in the [weighted workload](../tools/bench/README.md).

Run the [cached LWC1 timing cases](../crates/pinch64-core/src/boot/tests/lwc1.rs)
with `cargo test --locked -p pinch64-core --features native-cpu --lib -- lwc1 hot_cop1`.
Check the resident CLS1, DTI1 and CLA1 contrasts at both Count half
phases. For CLA1 also compare the load-only and spaced absolute times.
Use the destination, consumer fields and cache path as negative controls.
Cut a cold slot load after the fill and restore its pending wait.
Check a generated block's consecutive loads and MFC1, the outstanding
wait on a refused multiply and the separate wait from a slot into the
next lap.

The [COP1 block tests](../crates/pinch64-core/src/reference/native_tests/hot_cop1.rs)
change CU1, FR and rounding mode after compilation. Check the raw paired
register halves, dirty word, Inexact cause and flag, and a dependent ADD
that reads the same result twice but stalls only once. Compare elapsed and
outstanding clocks separately. Observe a watched store after arithmetic,
an unimplemented input and an enabled divide-by-zero in a slot. The failed
operation leaves both FCSR and destination unchanged until ordinary delivery.
Check the restored exception PC, BD and handler wait. Bound a mixed-latency
backedge by an event and verify both engines on the [dot workload](../tools/bench/README.md).

For accelerated single-precision arithmetic, check both halfway directions,
an exponent carry and an enabled Inexact exception after a cached load.
Double a negative zero product, store and reload it, then subtract it
from itself. Require positive zero and the short operand latencies.
The [ties workloads](../tools/bench/README.md) sample FCSR immediately
after each halfway product and sum the excess of the rounded product over
1.5. Compare nearest-even and toward-zero on the same inputs.

The [resident arithmetic tests](../crates/pinch64-core/src/reference/resident/tests/arithmetic.rs)
check both register modes, all four rounding directions, CU1 priority,
an enabled trap in a slot and cuts through dependent operations. Compare
against integer IR, which bypasses resident execution and uses ordinary
APFloat arithmetic. A native run and a resident run can share the same
numerical shortcut. Check widening, an exact double product and truncation
against known bits and clocks. The [numerical tests](../crates/pinch64-core/src/cop1.rs)
also bracket the product exponents and fixed-point limits. Include native
CPU support to check compiled refusal before ordinary exception delivery.

```sh
cargo test --locked -p pinch64-core --lib -- cop1::tests reference::resident::tests::arithmetic
cargo test --locked -p pinch64-core --features native-cpu --lib -- cop1::tests reference::resident::tests::arithmetic
```

The [COP1 doubleword cases](../crates/pinch64-core/src/reference/native_tests/hot_cop1_memory.rs)
alternate full and paired register views after compilation. Check the
untouched register, raw bits, FCSR and dirty cache against backing memory.
A cold or watched LDC1 after SDC1 must preserve the old register. Only the
cold read owes a data port clock. Restore before retrying a misaligned
SDC1 in a slot and check the branch EPC and BD. Compare the [ring-cop1 workload](../tools/bench/README.md)
with its independently derived visit count and sum.

The [register and conversion tests](../crates/pinch64-core/src/reference/native_tests/hot_moves.rs)
check odd word pairing, doubleword transfers, control masking, sign extension
and a discarded GPR result. Retry a trapping control write in and out of a
slot and verify Cause.CE, BD and EPC. Mix zero and nonzero conversions in
a generated loop, then enable Inexact at a value between adjacent single
precision numbers. Split a double square root with an event, restore during
its wait and compare the dependent narrowing, sign and move results against
the uninterrupted run. Check the integer sum of the scale workload separately.

The [comparison tests](../crates/pinch64-core/src/reference/native_tests/hot_compare.rs)
exercise the live FR mode, including a refused odd double, a dependent
comparison ending a prefix and Invalid in a taken slot. Check the old
FCSR before retry and the cause, condition, exception PC and handler wait
after retry. The compare workload reads the condition back through CFC1.

The [branch slot tests](../crates/pinch64-core/src/reference/native_tests/branch_slot.rs)
enter a conditional through a forward branch, so a loop template cannot
satisfy the execution check. Verify both successors before and after a slot
overwrites the tested register. A cold or watched store in the slot must leave
the branch retired, its chosen successor pending and the transfer unperformed.
Restore that state and check continuation or the exact Watch exception, EPC
and BD. Charge the load interlock into the branch once and retain the slot's
load interlock for its actual successor. Stop both at and inside the pair.
For BEQL and BNEL, compare a taken cold store with an annulled one.
Only the taken case may attempt the transfer or keep a pending slot.
On annul, expect PC+8 and one pending clock with no data guard.
When the decoder folds a comparison of a register with itself, keep the
wait for a load into that register. Check both polarities and the annul
clock. Refuse a cold transfer in an unconditional backedge slot and retry
it at the slot PC. With a register-only slot, bound a repeating constant
backedge by the remaining budget. The [folded workload](../tools/bench/README.md)
stores each new term of a recurrence in a BEQ slot.
The [likely workload](../tools/bench/README.md) counts the slots that
execute as the predicate alternates.

The [COP1 branch tests](../crates/pinch64-core/src/reference/native_tests/hot_bc1.rs)
change the condition in the prefix and again in the slot. Check both
polarities, CU1 refusal, annulment before a cold load and a taken load
that must still use the sampled target after restore. In the bc1 workload
only the final 4,096 comparisons should execute the increment.

The [fallthrough tests](../crates/pinch64-core/src/reference/native_tests/fallthrough.rs)
exercise two short forward decisions and a direct backedge in one block.
Check each taken exit and a later pass that leaves through the second exit.
Watch the store in its slot and then the load immediately after it in
separate runs. Only the first trap sets BD and uses the branch EPC. Restore
both boundaries and compare the pending interlock, time and guest state with
ordinary execution. Change just the suffix in I-cache and check that the
old block cannot run. The [filter workload](../tools/bench/README.md) checks
the count and sum on paths that alternate between exits and complete passes.

Reverse the branch frequency with the [odds workloads](../tools/bench/README.md).
On the sparse path, stop at the first skipped word. Expect fifteen passes
of eight words and six more retirements before the stop. Change a skipped
word, then change only the slot at the target. A shortened prefix can still
run up to the target, but the next full pass must detect the change.
For a short unconditional skip, check overflow at both slots and the first
two target instructions. A slot load feeding the target makes the six-word
pass take seven clocks. Check events at and just after the final slot.

In the [shared-tail workloads](../tools/bench/README.md), first visit a
short tail through a different edge until it reaches the retry interval.
With a cold fallthrough, expect fifteen six-word passes and three more
retirements through the forward slot in one entry. Reverse the predicate
and keep the warm fallthrough for fifteen seven-word passes and the same
three-word exit. Check time, registers and the next PC on both paths.
Changing only the tail's slot in I-cache must prevent stale entry.

The [direct call tests](../crates/pinch64-core/src/reference/native_tests/direct_call.rs)
check JAL with a slot that reads or overwrites the new link. Stop before
the pair by budget, PC and event. On a refused slot, verify the link and
pending target before retrying a cold or watched store. Check exception PC
and BD against the call.

The [short call tests](../crates/pinch64-core/src/reference/native_tests/short_call.rs)
join a short caller and a resident callee in one guarded block. Check a
stop below the caller, a slot load consumed at the target, and the link
across an earlier untaken branch. Refuse the slot and then the first
callee instruction separately. Restore without generated code and check
that an overflow at the target has a clear BD bit. Change each span
independently, then check first-visit stops on a recursive call. Compare
the [two-call workload](../tools/bench/README.md) with the single-call loops.

The [call and return tests](../crates/pinch64-core/src/reference/native_tests/call_return.rs)
run a loop whose block follows a call into a leaf and back into the caller.
They compare requests ending at every word of two passes, and event cuts at
each tick, with stepping. A leaf that changes its link must leave at the
return. Dropping the return join, or comparing against a constant instead
of the live link, fails them.

Standalone return blocks require at least four words, including JR and
its slot. The branch slot tests vary register 31 in the prefix of one cached JR
block, including an unaligned target and a refused store. Verify the
pending target before retry and leave slots that replace the link to
ordinary execution. The [short return test](../crates/pinch64-core/src/reference/native_tests/hot_cop1.rs)
checks a cached SWC1, LWC1, JR and ADDIU in five clocks. A cold reload
must preserve the store and its one-clock interlock before retry.

The [backedge tests](../crates/pinch64-core/src/reference/native_tests/hot_backedge.rs)
use two linked nodes. Check five passes in one generated entry, including the
final untaken branch. Verify the accumulated sum, dirty counters, internal
waits and earlier passes on a watched store or a cold first load. A refusal
after progress is a side exit. Only calls with no retirements count as empty.
Bound the passes by an event and an instruction budget separately. For a
store in the slot, count only waits crossed before the event. Verify the
last wait after restore and at an untaken branch. If the next load refuses,
distinguish a cold cached line from an uncached, unaligned or watched
address. Check the Count samples with a multiply in the slot, including
near the last guest clock. Use [ring-next](../tools/bench/README.md) for
a load in the slot and an immediate consumer at the head. Exercise both
branch polarities and the maximum pass count in the backend and core tests.

When a whole loop cannot compile, the native engine can still execute
eight or more consecutive integer register writes before a load. Check
that one entry increments `side_exits` and `native_retired` without a
completed iteration or generated memory access. Compare register values,
guest time and the PC at the load with ordinary stepping. A fault there
must use the load's address and PC. An interior stop must prevent the
entry. The existing budget, event and instruction checks still cover the
whole loop.

For a caller longer than 32 instructions starting with a signed word load,
the engine can inspect just the first 16 resident instructions. The full
caller still determines the budget and stop checks. Verify that a hit
retires one read and the following register writes up to the next load,
including the interlock for an immediate consumer. The remaining caller
instructions can be absent from the I-cache. A cold first word must leave
the guest untouched until ordinary execution performs the fill.

For an indexed loop combining two masked coordinates, a failed lookup
can still retire the six register writes up to the first byte load.
Expect both a data guard and a side exit. Check that the failed row has
no generated memory accesses, even on a miss later in the chain. If a
previous row completed, count its reads and store once and compare the
store wait and next load PC against ordinary execution.

The reference and mixed engines share a skip for cached polls of any
length. A lap starts at LW, at a call, or at a LUI that forms the base
of the next LW, LHU or LD. A LUI-headed walk stops after a short lap.
Compare them with integer IR and single-retirement reference requests.
For short polls run the `short_cached_polls`, `short_uncached`,
`only_a_lui` and `unstable_loop_under` core tests. Compare a flag
reload, a likely branch, a call and an idle RSP's DMEM with stepping
in runs. The masked Status lap in these tests is never hinted, so
commit its proof directly. An uncached RAM poll must run every lap, and an unstable
LUI-headed loop is walked only briefly.
Check that a warm cached LW loop with a call and overlapping stack writes
restores the complete register and D-cache state, including dirty bits.
Compare its retirement count, load and store interlocks, guest time and state
against ordinary stepping near a budget or event. An unmodeled change, a miss
or a stop PC must still reach the ordinary path. In mixed execution the skip
counts toward `reference_retired`.

For a short caller with a long callee, run the `cached_call_poll` tests.
Check both outcomes of a likely branch and stop with the annul clock owed.
A call can mask and restore interrupts if Status and the full COP0 write
latch return to their entry values. A pending Compare inside the masked
interval must stop batching and reach the exception after interrupts are
restored and the following store has retired. Refuse even a temporary
enable beyond the entry mask, including
when the call would otherwise restore all state.

Run the `timed_poll` tests with and without `native-cpu`. Count the
idle SP register and local reads separately. Check the last dirty
timestamp through Count wrap on alternating clock phases and confirm
the backing RAM is untouched. Compare a deadline just before, at and
after a whole iteration with single-instruction requests. Stop during
an SP_STATUS wait, restore and reach expiry. Include a path with
different lap lengths and verify the stored sample against the
actual start of the final lap. Require refusal for an
overlapping load on either side of the timestamp, a watched SP word,
a semaphore read, a running RSP or active SP DMA. The
[`deadline` workload](../tools/bench/README.md) checks the age of the
last timestamp and the value computed from all four SP observations.
Include a changing arithmetic loop with an ADDIU head and a returning
helper as a timing control. Reexamining its callee on every lap can
cost as much as executing it.

For short reference loops with a store at the backedge, run
`cargo test --locked -p pinch64-core --lib cached_store_loop`. Compare with
single-instruction integer IR execution, including the cached load interlocks,
the last uncached store's outstanding wait and a dirty cached alias of its destination.
For LHU, check zero extension from a halfword offset and leave odd addresses
to normal exception handling.
A missed lookup leaves the entire new iteration to ordinary stepping.
Reuse a decoded body only within one request. At the same PC, change
a load consumer and verify both the result and its interlock change.
An unsupported replacement must leave the guest untouched.
Check a stop before a delay-slot store and preserve the branch's pending slot.
When SH or SD immediately precedes the branch, check that a following ADDIU slot
cannot change the store operands or branch decision. Saturate the write buffer
and stop inside an admission wait. The store should have retired, with the
branch still to execute. For SD, check all eight bytes in big-endian order,
the final pointer after loop exit and resumption after the wait. A word-aligned
but doubleword-misaligned destination must take the ordinary store exception.
For SB immediately before the branch, require a resident KSEG0 destination.
Check the dirty byte in the cache and unchanged backing RAM. A store miss
must leave the entire iteration to ordinary stepping, including any register
updates before the store. The branch after SB has no cache interlock.
All these loops honor the next device deadline even when a read-only idle
loop can pass it.

The native diagnostic discovers short loops that already took a backward edge.
Register-only loops can leave through a forward, non-link, non-likely branch
with its delay slot committed and its exact prefix retired. A loop with a
likely backedge can also take this exit and read cached words in one line.
When the head is an ordinary instruction, count it on every path and check
its writes against the load base. When the head is itself a likely branch,
generated execution skips the head slot on fallthrough.
A taken head with a supported register write commits the branch and its
slot. When its target is the instruction immediately after the slot and
the slot leaves the cached load base alone, both paths continue in generated
code. Reserve the longer path for every iteration. Count the slot only
when taken, including on an iteration ending in a later side exit. Other
register slots exit at the target. Unsupported slots return to ordinary
execution at the branch on a taken head. Backedge fallthrough counts as a side exit before
the annulled slot. On cartridge, charge each skipped head slot one clock
even when the head cannot rejoin. A terminal annul leaves one tick pending
at fallthrough, including after a halfword fill. Check each prefix against guest time,
retired instructions, and executed reads. Mixed loops support
aligned words in one cached line. Check an adjacent LW and dependent
ADDIU at a deadline, with Compare enabled and during SP DMA. A cached
load in a branch slot can leave a clock pending on either exit. Change the
fallthrough instruction outside the compiled region and recheck the
decision. Include a forward exit with a load in its slot and a read-only
leaf that exits before TEQ after a completed load delay. A warm loop of
LW, SW of the loaded word, LW, BNE on the reloaded value and a register
update in the slot takes seven clocks. Exercise a deadline after the
next load delay and before the branch. On a likely fallthrough, check
that the load delay has elapsed and only the annul clock remains pending.

For straight-line register or cached word loops, run
`cargo test --locked -p pinch64-core --features native-cpu --lib native_word_product`
and repeat the three-engine boot comparison with `product.z64`.
Check both sign-extended halves of MULT and MULTU, including a signed
operand swap that changes only HI. Carry LO across a backedge and count
four extra cartridge clocks per multiply in addition to memory interlocks.
Stop during a multiply, restore and issue MFLO after its remaining clocks.
Leave a multiply in a delay slot or an MFLO changing the cached base to
ordinary execution.

For a linear fill, a loop can instead store
one invariant word or doubleword to uncached KSEG1 RDRAM and advance the
pointer by the store width in the branch slot. A four-byte ADDI is safe
only under the same destination guard, including on the final iteration.
An unrolled word fill can also store the same value at consecutive
four-byte offsets starting at zero, then advance the pointer by the full
span before the branch with an inert slot. Admit each store at its
own issue clock, including the wait for any preceding store. Check a
sequence that fits the four slots and a burst that exceeds them.
A halfword fill can advance the pointer by two with ADDIU before a
likely backedge and store an invariant halfword at the new address in the
slot. A fallthrough retires the increment and branch but annuls the store.
A budget ending on a taken slot must retain its pending memory stall.

An ordinary backedge can instead follow an invariant SH and ADDIU by
two. In this form an earlier ordinary branch exits outside the loop,
including to a lower address. Both slots and the prefix use only
register writes and leave the store value and pointer unchanged.
Check that an early exit executes its slot but issues no store or
increment for that iteration. Compare complete iterations against the
reference at the original store issue clocks, including a full buffer.
A completed backward side exit can identify an enclosing loop. The dispatcher
rechecks stops, events and instruction visibility before entering it.

Leave any iteration that straddles a page or deadline to ordinary execution.
Generated code computes the register effects and iteration count. The native runner writes the completed prefix, including
hidden bits, within one page. Headless counts these stores in `native_retired`
and reports them by width in `halfword_writes`, `word_writes` and `doubleword_writes`.
Stall ticks advance guest time without adding retirements. Check a
boundary inside a store stall against ordinary execution. Restore with
the store already visible and confirm that a later write survives.

For a D-cache Hit Invalidate or Hit Writeback Invalidate loop with a
four-byte ADDIU pointer step, ordinary backedge and NOP slot, check
that native execution retires four instructions per miss. It stops at
the first matching line or the end of the aligned cached KSEG0 page.
Compare a dirty hit against ordinary execution through the stall and
restart. Only the writeback form should change RDRAM.

Also test a line-aligned walk that increments a separate cursor by
16 before CACHE and copies it to the base in the ordinary branch slot.
Require equal pointers on entry and stop within the current 4 KiB page.
A writeback hit must return to ordinary execution before the increment.
For Hit Invalidate D, check that every completed iteration discards a
matching line without publishing dirty data. Limit the budget just
before a dirty hit and let a second run fall through on that hit with
budget left. Check both pointers, the next PC, cache contents and RDRAM.

For a forward byte copy with an unsigned byte load, advancing source,
byte store, register update and ordinary backedge advancing the destination
in its slot, check both live cache hits. Also check the register update
before the store, including a transformation of the loaded byte. Neither
pointer may be the target of this update. Stop each run at the first line
boundary on either pointer. Check overlapping copies in issue order, including
a load that consumes an earlier store, and verify misses or watchpoints
return to ordinary execution before the load. Headless reports generated
accesses in `byte_reads` and `byte_writes`.

For a signed halfword selecting a table row, verify the unsigned bound
before the conditional MULT and LHU. In the conditional lookup fixture,
a hit retires 17 instructions in 22 cartridge clocks and reads two
halfwords. An out-of-range row retires 11 in 12, reads one halfword,
preserves HI/LO and stores zero even with an invalid table base. The entry
LH feeds SUBU on both paths. When the first common instruction consumes
the LHU result, charge one additional clock only on a hit. The entry
guard computes the row, product and selected address from live inputs.
Generated code commits the register results, common updates, store value
and branch decision. Count one halfword write on either path. Check that
a needed miss, fault or intervening deadline leaves the entire iteration
to ordinary execution. For a KSEG1 destination, time the store at its
position on the selected path. Verify the free-slot case and several
skipped rows with a full buffer. Verify the halfword and hidden bits in
RDRAM and check that a dirty cached alias retains its original bytes.
Revalidate the inputs
and destination on every backedge. Check one generated entry per committed
iteration and leave the first miss at the loop head.

For a cached unsigned byte indexing a signed word table, check each hit
against the live cache. A miss or an intervening write to the index or
a still-needed table base must leave the loop to ordinary execution.
The direct fixture retires seven instructions through the ordinary branch
and records one byte read and one word read. When a masked coordinate
selects another byte first, expect two byte reads and one word read.
The one- and two-coordinate fixtures retire 13 and 17 instructions
respectively. Check that the second masked value survives the word load
and both coordinate updates retire.

For a halfword store to aligned, answered KSEG1 RDRAM, count one more
retirement and one halfword write per completed slot. Check the address
after the updates, the low halfword in big-endian order, hidden bits and
the unchanged cached alias. Recheck the lookup on each iteration. Verify
that a full store buffer delays the next iteration and that the last wait
remains pending on exit. Bound the batch by retirement and event limits.
For every other destination or store width, check the pending delay slot
on both branch outcomes. Ordinary execution must still account for cache
stalls or a fault attributed to the branch.

For a signed word scan, require LW at the original aligned cached KSEG0
cursor, register operations that preserve it, and ADDIU by four in the
ordinary backedge slot. Check the slot on both outcomes. A negative word
in a dirty line must terminate the signed search even when backing RAM
still holds a positive word. Count one word read per generated iteration.
Stop at the current line even if the next line hits. Compare time, state
and pending slot with reference and IR across an event before the final
increment. A misaligned cursor must reach the ordinary load fault.

For an unsigned halfword scan with a leading branch-likely and ordinary
backedge, check that only a completed iteration reads a halfword. Require a
single ADDIU by two before LHU and no other change to the source pointer.
The first address uses the sign-extended word result. End the batch at the
last aligned halfword in the live cached KSEG0 source line. On a forward
exit, retire the forward slot but skip the load. On a taken head, replay
the branch and its slot through ordinary execution, including any fault.
Count the annul clock only on the continuing head path. Check the ordinary
backedge slot on both outcomes and compare the register, time and cache
state against reference and integer IR.

For a signed halfword copy, check aligned cached KSEG0 lines on both
pointers. After LH and two scalar updates, both pointers advance by two.
The ordinary branch slot stores at the previous destination on both
outcomes. Check sign extension, big-endian bytes, forward overlap and a
stop before the slot against stepped execution. Bound each entry by
both line ends. Count generated accesses in `halfword_reads` and
`halfword_writes`.

For a single cached byte store with register-only work and an ordinary
backedge, require one pointer increment. A zero displacement uses the
cursor before that increment. A displacement of −1 uses the advanced
cursor. Reject a mismatched order. Exercise a changing low byte, a
deadline between branch and slot, and a store watchpoint. Check that
generated stores contribute no byte reads.

For a forward copy with a store through the advanced destination, check
the matching stride and displacement for each of SB, SH and SW. Use
cached KSEG0 lines, unsigned byte or signed halfword/word loads and
register updates in issue order. Recheck both line hits after a generated
backedge. A single reservation can cover several generated calls. Check
that each call stops at the first line end, the next call sees prior
stores, and a later miss preserves the completed prefix and any owed
slot wait. Compare the dirty bytes and full register results for distinct
and overlapping lines, including a transform that consumes a prior store.
A slot store can leave an interlock on either branch outcome. Exercise
a cold line, misalignment and a watchpoint before the generated entry.
The [streams benchmark](../tools/bench/README.md#compare-builds) combines
a byte fill, word transform and byte copy across many lines.

For a loop with a bounded read-only leaf, compare the old link seen
by the caller with PC+8 seen by the call slot. Check the return slot
before the loop decision and the closing slot on both outcomes. Exercise
a bare return and a register body with the [`calls` and `leaves` benchmarks](../tools/bench/README.md).
Both publish the loop count and the link seen by the slot.
Check the combined 32-word limit, stops in either range, changed code,
and refusal if the return address can change. For up to four live cached
inputs, reject even a pre-call change to a load base. Count the caller
through the call slot on early exits from the leaf.

The [HI/LO tests](../crates/pinch64-core/tests/cpu/reference_hi_lo.rs)
exercise signed DIV with full-width operands. Run
`cargo test --locked -p pinch64-core --test cpu reference_hi_lo::`. The random
sweep regenerates inputs offline with the [CC0 generator](https://github.com/Thar0/N64-IntegerMulDiv-Test/blob/ba98a31ff5491be866a94b69230589d235464b5e/src/test_main.c#L8-L10)
from seeds 2 and 65521, advancing both before each DIV. Check the four
big-endian doublewords RS, RT, LO and HI per row against the SHA-256
of the random portion of Thar0's [hardware recording](https://github.com/Thar0/N64-CPU-Tests/tree/fca9f40600f3bad680235b55d5a6ada486094418)
([CC BY-SA 4.0](https://github.com/Thar0/N64-CPU-Tests/blob/fca9f40600f3bad680235b55d5a6ada486094418/LICENSE.txt)).
To verify the expectation independently, hash `div_data.bin` from
`0x803c0` through EOF (final image at `0x80080` plus 26 directed rows
of 32 bytes). No download is needed to run the test.

For a directed console check, hold RT at `0xffffffe800000030` and vary RS
over 31, 32 and 33. The last quotient decision is 32 units from a repeat
boundary. Capture both full registers for each pair. The first pair is
covered. The other two remain unresolved. Preserve the pre-DIV state on
refusal. A generated leaf may use its narrower lowering only with a proven
sign-extended divisor. Compare a signed load with a full-register copy
and resume in another engine partway through the wait.

A signed word divide updates HI and LO and
occupies 37 clocks in a warm cartridge loop. Count a delay from an
immediately preceding load of the divisor separately. Check a deadline inside the
interlock, including the pending ticks after restore. A branch that skips
the divide incurs no divide stall. A true equality trap immediately after
the divide must leave its result and stall intact when exiting before the
trap for reference delivery. Cached KSEG0 and cached 32-bit kernel TLB mappings are eligible,
subject to rechecking the live mapping, store permission where applicable, and
the guest instruction words of both caller and callee at every entry. Reference
execution handles work outside those guarded windows, including cache misses
and due device ticks. A supported fixture must show native entry.
The mapped benchmark exercises cached TLB translation. The audio-poll
benchmark exercises reference fallback.
The headless field runner and SDL cartridge diagnostic accept `--engine native`
in a `native-cpu` build. Both use the ordinary cartridge session, including VI line scheduling,
input, precise exception handling, PCM, and renderer completion. Compare the
field, memory, audio and machine reports and check the native attribution.
Each adapter owns the selected engine across field requests, and snapshots
contain guest state. The SDL diagnostic defaults to reference execution.
Libretro defaults to reference execution. Its [native CPU build](../crates/pinch64-libretro/README.md#try-native-cpu-execution)
selects the same native field runner for cartridges. Check for the first
positive retirement report in the frontend log. Compare frames, PCM,
input and save memory against the reference build. For state comparisons,
build the reference adapter with `--features rdp,pinch64-host/native-cpu`
to match the core fingerprint while leaving the adapter's `native-cpu`
feature off. Restore in both directions and check the next fields.

For a headless qualification run, use `cartridge run --engine native
--require-native-retirement` with the usual image and field count. This adds
a completion check across the run. At least one generated entry must retire
guest work, including a prefix before a side exit. Compilation and immediate
exits alone fail with status 1 and keep the report. Other requirements still
apply. A pass permits ordinary fallback and establishes no minimum coverage
fraction or speed. Omit the flag to measure fallback-only workloads.
The SDL cartridge diagnostic accepts the same flag with `--engine native`. It
judges the engine since the last reset, state load or restore when the run
ends, fails a control `quit` and the exit status, and measures no interval.

If CPU code publication fails, `cartridge boot` and `cartridge run` report
the reason on standard error. Refusal can occur when allocating code or
when finalizing it. New CPU compilation stops on that engine,
including across a restart. The execution report still counts actual work.
To qualify refusal on a capable host, repeat a positive generated run in
a separate process with dynamic code prohibited for that child. Check the
effective policy and compare the guest report, replay traces and restored
state with ordinary execution. With denial from launch, require zero
compiled regions, entries and generated retirements, a single CPU compiler
attempt in `demand:0` and successful ordinary continuation. The compile
failure fallback count can include repeated visits to a failed plan.
With `--require-native-retirement`, verify exit status 1 and the diagnostic.
Keep renderer and RSP requirements separate when the same policy can
prevent those components from running generated code.

#### Measure a native CPU interval

With `--engine native`, run the same workload with `--cpu-interval demand:N`
and `--cpu-interval stop:N`. Use a decimal count of completed requests,
including blank requests, from zero through one less than `--fields`.
Both runs use demand compilation up to that boundary. The second then
disables CPU compilation for the rest of the run. Use `stop:0` for ordinary
execution from boot with the native engine's retirement accounting.
The guard checks on existing code still apply. Unseen or changed code
can always use ordinary execution. Neither option changes RSP compilation.

The optional `execution.interval` gives `policy`, `after_request`, and
`status`. When `measured`, its entry, zero-retirement entry, retirement,
compiled region, byte and compilation time counters cover only the
remaining requests. Outer counters still cover the whole run.
`compilation_attempts` counts CPU compiler calls including failed ones.
Cached refusals can recur without another compiler call. `elapsed_ns` is
wall time from just before the next request through the last request's
diagnostics, including any later roundtrip. A restore at the starting
boundary precedes measurement. Final exports and report formatting follow it.

An early marker can prevent the next request. In that case the interval
has status `not_reached`, no measurements and exit status 1. A compiler
call in a stopped interval also fails the run. With an interval,
`--require-native-retirement` checks only work during the interval.
See the [paired comparison](../tools/bench/README.md#measure-cpu-compilation-and-reuse)
for changes in code coverage and time. This same-process experiment does
not exercise loading prepared code or operating-system restrictions on JITs.

To see where compilation falls during a run, add `--cpu-requests` with
`--format json`. Each `fields[]` entry then has `execution` with the CPU
work of that request: `compiled_regions`, `compilation_attempts`,
`compilation_ns`, `native_retired` and `reference_retired`, and
`elapsed_ns`, the wall time of the request's emulation including its
compilation. Apart from `compilation_attempts`, the counters sum to the
outer counters of the same names. With an interval, all five sum over the
requests after the boundary to the interval's. Text output omits them. Times vary between runs,
so compare a transition's compile burst across repeated runs, not one
value. Without the option the report is unchanged.

#### RSP issue attribution

For RSP execution, build headless with `native-rsp` and pass
`--rsp-block-stats` to `cartridge run`. Such a build runs blocks by default
on x86-64. Compare separate processes with
`PINCH64_NATIVE_RSP=0` and `1` on the [rsp cartridge](../tools/bench/README.md).
Check that the guest reports agree after removing the optional top-level
`rsp_blocks` object. Text mode prints the same object after `RSP blocks`.

To see where RSP compilation falls, add `--rsp-requests` with
`--format json`. Each `fields[]` entry then has `rsp_blocks` with that
request's `compiled` plans, including replacements, and `compilation_ns`,
the host time in RSP compiler calls. Text output omits them. Times vary
between runs. Without the option the report is unchanged.

To prepare RSP plans before they are needed, record a run with
`--rsp-spans-out FILE`. It writes the IMEM word sequences of the plans that
run compiled on demand and that do not depend on their address, meaning
they hold no JAL, JALR, BLTZAL or BGEZAL. Branch and jump targets are block
exits, not plan code. The file starts with `pinch64-rsp-spans 1` and then
has one sequence per line as eight-digit hexadecimal words. It holds the
cartridge's microcode, so it is created with mode 0600 and must stay out of
Git, issues and logs. JSON `rsp_spans_out` gives `spans` and `written`. A
later run with `--rsp-prepare FILE` (repeatable) compiles initial plans for
those sequences before the first request. A block whose covered words equal
one uses that plan once instead of compiling, after the same live IMEM,
entry pipeline and clock checks. JSON `rsp_prepare` gives `status`. When it
is `prepared`, it also gives the `spans` offered (repeats of a waiting plan
count once), the plans `compiled`, the spans `refused` (linking, too short
or long for a block, words a block cannot cover, or past 4,096 waiting
plans), the plans `used`, and the preparation's `compilation_ns`. A file
that is unreadable or malformed gives `rejected` with a `reason`, prepares
nothing, and the run continues on demand.

With `--rsp-requests` and a `prepared` result, each request also reports
`fields[].rsp_blocks.prepared_used`. It counts waiting plans taken during
that request. The sum equals `rsp_prepare.used`. Once a plan is taken,
executing it again adds nothing. The count is zero for idle requests, when
blocks are off or when every span was refused. If preparation was omitted
or rejected, the field is absent.

With preparation, `rsp_blocks.compiled` counts only demand compilations,
so it falls by `used`. To measure compiler time for the run, use
`--rsp-requests`, sum `fields[].rsp_blocks.compilation_ns` and add
`rsp_prepare.compilation_ns` once if preparation succeeded. The top-level
`rsp_blocks` JSON has no time field. In the core,
`Machine::rsp_compilation_stats()` and `Machine::rsp_block_stats()`
both include preparation in their cumulative `compilation_ns`. The [bench
comparison](../tools/bench/README.md) assumes every running plan was
compiled on demand, so do not pass `--rsp-prepare` through it. A run that
both prepares and records writes only the plans it compiled on demand.
Turning RSP blocks off during a run frees unused prepared plans. With
`PINCH64_NATIVE_RSP=0` they are compiled but never used. Guest results must
not change. Compare the per-request compile tail with `--rsp-requests` on a
workload that was left out of recording.

If code allocation or finalization returns an error, `cartridge run`
reports the first RSP publication failure on standard error even without
statistics. To check this separately from CPU compilation, use the default
CPU and repeat a positive `rsp-compute` run with executable memory denied
to that child from launch. Expect one diagnostic, zero compiled plans,
all issues outside blocks and the same guest report as with blocks off.
Ordinary playback can continue. `--require-rsp-segment` must still fail
without generated scalar work. This check does not cover provider panics
during instruction-cache synchronization.

- `enabled` reports the runtime switch. Require positive `segment_calls`
  to establish that generated RSP scalar code ran. A block run makes at
  most one such call. A block of only vector words still runs them from
  generated code but counts no scalar call.
  A generated MFC0 from SP_STATUS counts as a scalar operation. Check
  the [`rsp-signal` guest](../tools/bench/README.md#compare-builds) for
  a live status change across windows and the
  [lead tests](../crates/pinch64-core/src/reference/rsp_lead_tests.rs)
  for a CPU signal that invalidates a projected read and store.
- `runs` and `clocks` count block executions and the RSP clocks covered,
  including pipeline waits. `block_words` counts all words in those runs,
  including direct jumps, delay slots and discarded leads. An issue pair
  contributes two words in one clock. `interpreted_words` counts words
  handled by the vector unit or interpreter **inside** those runs.
- `builds` counts timing entries including refusals, `compiled` counts
  successful compilations shared across pipeline variants, and
  `flushes` counts cache size resets. `promotions` counts successful
  replacements included in `compiled`. Only the initial compilations
  (`compiled - promotions`) need distinct timing entries.
- `product_words` counts VMUD, VMAD, VMULF and VMACF executed directly
  in generated code. `sum_words` counts generated VADD, VSUB, VADDC
  and VSUBC. `select_words` counts generated VLT, VEQ, VNE, VGE, VCL, VCH,
  VCR and VMRG.
  `logic_words` counts generated VAND, VNAND, VOR, VNOR, VXOR and VNXOR.
  `move_words` counts generated VSAR, VMOV, MFC2, MTC2 and CFC2.
  `transfer_words` counts generated LBV, LSV, LLV, LDV and LQV with
  their corresponding stores, plus LRV, LPV and LUV.
  These counters include discarded leads. A
  [hot vector plan](EXECUTION_STRATEGY.md#rsp-block-compilation)
  can move committed words from `helpers` to `generated` without changing
  their sum, the scalar call count or the covered clocks. Check the
  [fixed-point](../tools/bench/README.md#rsp-product-check),
  [fractional](../tools/bench/README.md#rsp-fractional-product-check),
  [sum](../tools/bench/README.md#rsp-sum-check),
  [selection](../tools/bench/README.md#rsp-selection-check),
  [clipping](../tools/bench/README.md#rsp-clipping-check),
  [logic and move](../tools/bench/README.md#rsp-logic-and-move-check),
  [transfer](../tools/bench/README.md#rsp-transfer-check),
  [quad transfer](../tools/bench/README.md#rsp-quad-transfer-check),
  [vector byte](../tools/bench/README.md#rsp-vector-byte-check) and
  [packed load](../tools/bench/README.md#rsp-packed-load-check) guests.

Use `--require-rsp-segment` to enforce the scalar check in unattended runs.
It includes the RSP block report and exits with status 1 if no generated
scalar segment ran, even if a block ran only generated vector operations
or calls to handlers. The option leaves the runtime switch unchanged.
A successful call anywhere in the run satisfies this RSP requirement.
Use the separate CPU requirement when both engines must execute generated
code. Other completion checks still apply.

Those host counters include local run-ahead. Even discarded work can
satisfy the segment requirement. The separate `rsp_blocks.issued` object
counts each successful CPU-clocked RSP instruction once, from the first
request through the last. This includes BREAK. A pipeline wait, an idle
clock after a taken branch and a failed issue each contribute zero. A
retry counts when it succeeds. Discarding a lead restores the counts
before replay. Guest snapshots omit the observer and a restore preserves
the running totals. Manual RSP stepping lies outside this interval.

| Counter | Successful instructions |
| --- | --- |
| `generated` | Words lowered into a generated segment. JALR contributes one for its target and link together. |
| `helpers` | Vector compute, vector transfers and COP2 moves that called core handlers inside blocks. |
| `jumps` | Direct J resolved by the block exit alone. Its slot counts separately. |
| `outside` | All other issues, including ordinary local vector batches, external moves and DPC_CURRENT poll laps a lead skips. |

The separate `rsp_blocks.issue_pairs` counts completed dual issues across
all four categories. Both words enter `issued` on success, including when
the second word had to retry. A discarded lead contributes no pairs.
Subtract `issue_pairs` from total issued words to get the number of clocks
that issued instructions. A two-word SP DMA poll in a branch and its slot
uses different clocks and contributes no pair.

With RSP blocks disabled every word is outside and pairs still count.
Check the headless
scalar fixture's 260 issues (two initial words, 64 trips of four, store
and BREAK), the mixed fixture's 35 issues (16 ADDIU and VXOR pairs plus
initialization, store and BREAK) and the vector fixture's 33 (16 loads,
16 stores and BREAK). The
[lead tests](../crates/pinch64-core/src/reference/rsp_lead_tests.rs)
discard completed blocks after one CPU-visible instruction and check
repeated faults and restores. Enable `native-rsp,rdp-output-window` together
to exercise refusal and retry across draw publication. Omit instrumentation
for ordinary timing comparisons and measure its cost on the workload.

#### Rendered native CPU execution

To exercise real renderer output and generated CPU work in the same session,
initialize the pinned renderer and run the directed headless fixture on a
Vulkan device:

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo test --locked -p pinch64-headless --features rdp,native-cpu \
  --test cartridge_run native_cartridge_fields_preserve_rendered_output_and_guest_memory -- --nocapture
```

The fixture checks the rendered framebuffer and a separately calculated CPU
memory result. It requires actual generated retirements and matching field
reports.

### Compiled code replacement cases

Use authored programs with independently specified results. Compare ordinary
and accelerated execution at the affected boundaries, including timing,
pending work and final state. Require positive generated work on the intended
path. A correct fallback can verify an exit but cannot qualify a compiled hit.

- **RSP.** Warm a resident microcode block. Use SP DMA to replace only its
  prefix with scalar code that branches into the untouched suffix. Place
  the delay slot at the boundary. Include an overlapping cached block, a
  second replacement and a restore between generations. Check the old prefix
  cannot execute after replacement, the suffix still works, and the slot,
  DMA effects and pipeline waits occur exactly once.
- **CPU.** Warm a path with an unrelated invalidation, change backing RAM,
  then execute guest index and hit cache operations both normally and in a
  branch delay slot. Target the current line and the successor separately.
  Verify stale cache visibility before invalidation, correct refetch and
  precise next PC. Compare observation on/off. Exercise active links and
  pending compilation when supported, including a late stale result.

### Routine recognition controls

For E17/E18, pair a known match with a changed body after a matching prefix,
identical bytes with a different mapped callee or data dependency, a relocated
copy, overlay reuse and a modified revision. Require the dependencies actually
assumed by the substitution. Check a valid relocation still works where
claimed. Ambiguity, stale context or an unmodeled device effect must preserve
ordinary execution before any replacement effect. Exercise direct and indirect
entries. A correct identification still needs the equivalence checks below.

### Native specialization and services

For M6-02/E17, compare the best ordinary compiled form, an improved compiled form
and the proposed native equivalent. Qualify its code identity, calling convention,
memory/aliasing and fault conditions, flags,
time and event effects. Cover refusal before effects and any partial-state resume
it exposes. Measure total benefit after recognition, guards, state transfer and
maintenance cost. A failed specialization may still justify an ordinary compiler
improvement without authorizing substitution.

The E18 authored service experiment starts when an authored program can exercise
the selected service interaction and real compiled callbacks. It does not require
whole-game support, all M2/M3 closure, cache adoption or beta delivery. Use a guest
baseline with a timer, message queue, yield/resume and a supported dynamic-code or
indirect-call boundary. Independently specify blocking/wake order and callback
effects. Test timer expiry, pending queue operations, yield and callback return,
then reuse the same native service in a second independently built fixture.

For shared-machine classification, **every exposed stop, yield, event and restore
boundary** must materialize ordinary guest continuation, including pending effects.
Disable native substitutions and artifacts, restore a claimed compatible checkpoint
and continue through reference/IR execution. Explicit Rust service state is
insufficient if ordinary execution cannot represent the needed continuation.
Such a service needs a separate experimental runtime contract and exact
re-entry/recovery boundaries, or a narrower scope that the ordinary machine can
represent. A mismatch within a claimed shared-machine contract remains a defect
or qualification failure.

An executable result must establish shared-machine viability, a justified separate
runtime scope, or insufficient benefit. A stub or design diagram cannot close the
experiment. Later product acceptance separately qualifies load/run/stop/relaunch,
output, input, hosts and distribution. Check ordinary-save compatibility through
preserved originals and cold game reloads in every claimed direction. Checkpoints,
replay, rewind, netplay, achievements and libretro each retain their actual feature
contract. A matching save size or a successful export does not qualify them.

The historical E20 [prepared-runtime proof](#prepared-native-gameplay-and-transfer)
used scoped authored results without requiring a positive E18 result.
[Current research](IMPLEMENTATION_PLAN.md#december-23-status) has separate gates.

### Transfer and maintenance evidence

Freeze a candidate's shared implementation before testing a relevant withheld
workload. Choose a related title for family reuse and an unrelated title when
claiming broader transfer; modified builds and near matches test rejection.
Record the benefit, code reused unchanged, new data/adapters, shared changes,
exceptions, investigation effort and failures. Recheck affected existing cases
after the shared implementation changes. This protocol can use a small cohort
for each question and the existing issue/result record.

For native expansion, show both directions of reuse. An emulator observation
must improve native preparation or diagnosis, and a native-side discovery must
improve a shared machine, compiler, analysis or regression case. Keep the common
implementation revision fixed for the second-game comparison and disclose any
forks. Carry accepted behavior through a relevant game revision or modified build
and a compiler/timing upgrade, recording revalidation cost and regressions.
Call a diagnostic or preparation benefit by its measured result; neither is
evidence that native execution became faster.

## Compatibility and regressions

### Compatibility evidence levels

Record the highest demonstrated level for the exact build, content revision,
scenario, and host path. A lower level is useful during development.

| Level | Required observation |
| --- | --- |
| Boots | Normal cartridge boot hands control to game code. A loader, logo, or lit VI alone cannot establish the handoff. Direct-load diagnostics are recorded separately. |
| Title/menu | Reaches a recognizable in-game title or menu and responds where interaction is expected. |
| Gameplay demonstrated | Completes a named interactive objective with the required video, audio and input available. Record the path and any material issue. |
| Playable | A representative session meets its predefined objectives at the game's intended speed, with usable video, sound that keeps playing and working input, without blocking faults. Any progress the game keeps is there after an ordinary save, quit and cold start. Record whether stock settings sufficed, the tested modes and the session limits. |
| Verified through completion | A recorded playthrough reaches the declared ending or completion objective from a specified start, with material issues and settings recorded. This covers the paths played. |

Playable is what the site promises a player, so all of it must hold on the
tested edition, platform and settings ([#1967](https://github.com/boburning/pinch64/issues/1967)):

- **Speed.** In ordinary 1× play, without fast-forward or slow motion, guest
  time keeps up with real time. Compare the two over each
  [paced interval](../crates/pinch64-player/README.md#timing-boundaries),
  stalls included. Record the rate and every stretch below real time. A
  repeated or sustained deficit does not qualify. Slowdown that the original
  console also had is fine while guest time stays at 1×. A displayed frame rate can't show
  any of this, because many games draw 20 or 30 frames per second at full speed.
- **Sound.** Direct listening or an assessed capture from the real output device
  confirms it through the session. An [agent may perform the assessment](#validation-operators).
  A file or dummy output and queue counters can help find breaks but can't
  confirm sound.
- **Progress.** The game's own save survives closing the player and a cold
  start. A restored save state proves nothing about that. Use the saving state
  `not-applicable` only when no listed edition keeps anything, on the cartridge
  or a Controller Pak, and say in its note how that was established.

For example, a session that reaches every objective at 0.6 times real time is
Gameplay demonstrated, however usable it felt. So is one at full speed whose
progress came back only from a save state. One at full speed with confirmed
sound, continued from the game's own save after a cold start, is Playable.

Keep outcome separate from level. A failed objective at Boots can mean the
game started and a later check failed. Diagnose a startup failure only with
direct evidence of the failing boundary. Record passed, failed and the first
failing boundary, unsupported hardware/mode, skipped, timed out, harness error
or untested as applicable. Record effective defaults and any changes needed for
launch, play, or recovery. A run with a manual workaround can supply useful
evidence while remaining outside the default-playable cohort. Reaching an
ending with a blocking failure elsewhere does not qualify that other mode.
A game can be playable on its standard path while a Transfer Pak mode remains
unsupported.

Use [M5-02](https://github.com/boburning/pinch64/issues/39) for evidence and the
shipped compatibility inventory. Record build and toolchain, image revision and
region, effective guest options and accessories, host/driver/frontend, intended
scenario and evidence link. Preserve exact identity in the local record for
private game assets. For authorized test inputs, contributors may publish reviewed,
non-sensitive identification metadata, canonical content hashes, verified
catalog associations, official project links and scoped compatibility observations.
Follow [privacy and provenance requirements](../CONTRIBUTING.md#files-privacy-costs-and-license).
Keep collection inventories, local availability and paths, personal information,
credentials, unpublished reproduction artifacts (including recipes and input
recordings), saves and proprietary captures private. This permission does
not cover distributing games, firmware or patches.
An [automated retail survey](../tools/bench/README.md#survey-a-private-collection)
establishes Boots at most. Use the inventory to explain
compatibility. Unknown images retain generic launch.

The [compatibility inventory](compatibility.json) groups project observations
by content revision. Version 1 uses stable observation IDs. `compared_with`
links a rerun to its earlier observation. A null level means no level was
established. Other nulls mark details unavailable in the public record.
A passed objective applies only to the named scenario. Read its limits before
drawing conclusions about playability. For example, list the observed results
with `jq -r '.revisions[] | .title as $t | .observations[] | [$t, .id, .level, .outcome] | @tsv' docs/compatibility.json`.

Player summaries are optional. A `games` entry gives a title its
one-sentence `summary`, plain `answer`, `players` checked of `max`, `saving`
and `ending` states, `before_you_start` items and `platforms` with their
cited observations. Revisions join a game with `game` and name their
`edition`, with an optional `edition_note`. Each claim cites observation IDs
of that game in `sources`. Each platform note covers one revision. Repeat a
platform name for a different revision, keeping the citations separate.
Only apply a claim about players, settings, saving or completion where the
evidence covers the selected edition and setup.

The site derives player labels. Boots, Title/menu and Gameplay demonstrated
give Early test only unless a reviewer marks a Known problem with
`problem: true` and cites the matching failure. Playable requires the
representative session above on the named edition and platform. It covers
one player unless more are listed and makes no completion claim. Record
`platform` on Playable and Verified through completion observations and
`default_settings` (true or false) on Playable. Cite the qualifying run in
the summary and the answers it supports. Include `players` except for test
programs. A `works` or `with-setting` saving state cites a passed observation.
On Playable, `not-applicable` cites the qualifying run too.
List the required setting under `before_you_start` for `with-setting`.

Review contrary retests and changed defaults in the same PR, including
failures outside the original citations. Preserve the earlier test date and
build with the result they support. Narrow the current claim or explain the
different setup or objective with both records. A comparison link alone
cannot establish a fix or a regression.

For revisions with only automated survey records, the site generates a
limited description of the check. For other revisions, write or update the
summary in the same change. Player judgments require [qualified review](#validation-operators),
which may be performed by an agent. Survey completion alone does not establish
those judgments. The
[public view](../tools/site/README.md#sources-and-evidence) shows the labels.

Keep the release inventory in this one versioned, machine-readable source. Record
observation origin, title revision, mode, tested build/backend, scenario,
outcome and evidence links. Link comparable observations and regressions
without overwriting contradictory or older results. The [public view](PRODUCT_ROADMAP.md#public-presence-and-release-delivery)
can retain historical observations. A submitted report names a candidate case.
Promote its evidence only after reproduction and applicable independent
qualification. Deduplicate by content, scenario and first failing boundary
while preserving material differences.

For release claims, check that the observation and linked evidence together
identify the candidate package/build, host, mode, active CPU/RSP and renderer,
named objective, defaults, interventions, limits and result. Require a recognized
level and successful outcome for promotion. A missing link or unknown setting
leaves the affected claim open. Keep the original record when a new default
requires a rerun.

#### Modified games

Record a tested project manually in the same inventory. The unattended
survey assumes retail cartridges. Give the project its own game ID, the
creator's title and a `kind` of `hack`, `translation` or `randomizer`. Use
`homebrew` for independent software. Leave untested candidates out.

- For each output set `sha256` to the lowercase digest of the complete
  big-endian image after patching. Keep one revision per digest across
  the inventory. When two releases produce identical bytes, note both
  sources on that revision. Never transfer a result from the original.
- Set `image` to the HTTPS project or release page and `revision` to the
  actual release or generator version. Distinguish each `edition` by
  version, region and, where needed, a rebuild or case identifier. Record
  the author, base game and revision when known in `edition_note`. Mark
  preparation unverified if only the output could be checked.
- For a reproducible case keep the normalized base SHA-256, ordered patch
  names and digests, options and output digest. For generated games also
  retain the generator commit, seed, settings and overrides. Publish only
  cleared details in the edition note or linked evidence. Keep private
  recipes, images, saves and paths local.
- Cite the exact edition's dated observation, with effective memory,
  accessories and other settings in the usual fields. If startup blocked
  the check, record the failure and use `players.checked` of zero when
  no players were tested. A Playable or completion pass requires at least
  one checked player. Test saves in a separate profile.

### Peripheral qualification

Apply the existing evidence levels to a concrete device, mode and host path.
A report identifies hardware model/revision, software identity and region,
guest configuration including port and mounted media, host/adapter/frontend,
build and backend, expected observations, outcomes and unavailable capabilities.
Record whether the mode requires hardware, uses it optionally, or ran
successfully with the ordinary fallback. Keep protocol probes, game-mode
coverage and host integration evidence independently identifiable.

| Boundary | Representative qualification |
| --- | --- |
| Device ID, command and absence | Compare captures or independent expected bytes for Info, reset, valid and invalid packet lengths/CRC, busy/timeout and controller-present/no-accessory behavior. Exercise explicit insertion/removal and another port or channel to expose stale state and cross-talk. |
| Timing, execution and restore | Locate the guest observation and effect boundaries. Compare clean and restored runs across a selected pending command, input sample, media transfer or reset. Compare canonical data, flags, events and outputs across reference and applicable accelerated paths. Emulator agreement is complementary evidence. |
| Media and format safety | Compare committed contents through orderly restart, a rejected import or state, interrupted writes and replacement of a mounted medium. Check formatting, full/corrupt Pak handling and note interoperability for the declared workflows. For GB RTC, disk overlays and SmartMedia, test only the format, ownership and clock/write boundaries each slice introduces. |
| Host and output | Try the actual device or frontend and a representative capability refusal, reassignment or disconnect. Observe per-port input and rumble, and whether a printer, physical write, save export or network job occurs exactly at its committed boundary. Exercise repeated restore or speculative replay for the affected path and verify stale work cannot deliver there. |
| Retail and homebrew modes | Pair an authored, redistributable probe with a named game objective when it adds independent coverage. Example pairs include Stadium 2 rentals versus GB cartridge trade and GB Tower, Mario Artist base editing versus stored camera import or capture, Tetris 64 normal versus Bio mode, and ordinary Pokémon Snap photography versus kiosk printing. Verify the exact media/region and use case. |

Select one or a few discriminating observations for each change with
[M5-01](https://github.com/boburning/pinch64/issues/38). Keep private or long
retail/device experiments out of ordinary PR CI and track their actual result
in [M5-02](https://github.com/boburning/pinch64/issues/39). Use
[hardware and SDK evidence](PERIPHERALS.md#sources-and-reuse) for expectations
and the [architecture boundary](ARCHITECTURE.md#peripheral-state-and-host-boundaries)
for state and side effects. Qualify expanded peripherals when the owning
package explicitly adopts the affected path. The existing
[beta criteria](IMPLEMENTATION_PLAN.md#11-beta-acceptance-criteria) define the
PC release envelope.

### Automatic hardware qualification

M4-01 qualifies the shared [resolver](ARCHITECTURE.md#automatic-hardware-configuration)
and bundled data. Use small, independent table-driven cases and authored
diagnostics. M5-01 groups regressions by behavior. M5-02 records exact
revision, effective boot and port configuration, mounted media class, mode,
manual interventions, unavailable paths and evidence. A resolver case proves
the decision. A protocol probe or named game objective supplies separate
evidence for the resulting guest behavior.

| Cohort | Acceptance and observation |
| --- | --- |
| Identity and evidence | The same authored image in z64, v64 and n64 resolves identically. Same-serial revisions and regional cases can differ. Change a payload byte while keeping the header and show generic launch, with no inherited exact-revision claim or save adoption. Exercise unknown/homebrew defaults and explicit declared hardware. Missing, contradictory and out-of-scope claims do not become support or absence facts. Validate ambiguous aliases, broken equivalence references and deterministic offline release generation. |
| Boot, mode and selection | Cover the declared CIC/region variants, base/expansion memory and supported cartridge save boards. Verify cold boot uses the resolved configuration and unaffected modes remain usable when a selected feature is unavailable. For a verified two-accessory case, preserve the save path and prefer the selected feature only at a valid placement or through a safe change. Exercise per-port choices across all four ports, explicit empty, conflicts, host haptics absent and return to Auto. |
| Progress and transitions | With existing cartridge and Pak data, test startup, refusal of incompatible binding, host reconnect, a qualified manual swap and a failure during its preconditions or commit. Compare the last durable bytes and unchanged unaffected ports. Test pending SI and insertion ordering, independent media/writers where applicable, and a reset-only change. Show older state restore, rejection of incompatible configuration/media, and clear recovery without partial replacement. |
| Determinism and updates | Compare startup and continuation across reference and actually selected recompiled paths using identical effective settings and guest inputs. Replay qualified topology events and compare canonical device state and committed effects. Catalog updates leave active sessions stable and compatible states usable. Exercise older defaults with existing progress. Participating multiplayer modes reject mismatched effective topology or media and agree on accepted changes. Rewind/runahead/rollback qualification checks for speculative saves and duplicate output, or records why the path stays restricted. |
| Shipped paths and ownership | Exercise clean offline startup, player-facing conflict/recovery, per-port overrides and adoption of Auto on standalone and a real supported libretro frontend. On standalone, set profile Rumble Pak and an exact-content port-2 Empty override, save port-2 Auto, then cold-relaunch. Compare the result with the resolver's default and with separately clearing the override to inherit. Check the other three ports and durable card bytes. Verify matching effective settings produce matching guest observations, including when host output capabilities differ. Cover refused or unsupported device negotiation and stable serialization with frontend-owned saves. Android tests lifecycle and permission loss under its own host qualification. |

For the pre-boot choices, compare [inspection](REFERENCE_DIAGNOSTICS.md#cartridge-image-inspection)
with `pinch64-core`'s `cartridge_ipl3` tests. The destination cases check
the handoff register and video clock across byte orders. The FlashRAM
guests check both silicon IDs, including the unknown-model fallback, then
read progress after cold restart. Check raw and ZIP aliases of two
authored payloads that share a header with the command below. They must
keep distinct identities and the same inferred board. This check opens
no writable saves.

```sh
cargo test --locked -p pinch64-host --features archive-content same_header_and_board
```

The [retail save-board table](../crates/pinch64-core/src/save_boards.rs) is
taken from ares `mia/medium/nintendo-64.cpp` at `99a40a4`, lines 292–749.
Reproduce it from a local copy of that file. The script checks the file's
SHA-256, then compares each unconditional board and the set of IDs that
ares handles in a multi-line block or with an extra condition. It prints the
differences and exits 1, or exits 2 for a different input file. Review the
chips and conditions of those IDs in `retail_save` by hand. CI runs only the script's own tests, so a public
check never downloads ares.

```sh
curl -fLo /tmp/nintendo-64.cpp https://raw.githubusercontent.com/ares-emulator/ares/99a40a48677075c4b6b120ef69c656fe48fbed98/mia/medium/nintendo-64.cpp
python3 -I tools/catalog/save_boards.py /tmp/nintendo-64.cpp
```

The [Rumble Pak game table](../crates/pinch64-host/src/rumble_games.rs) is
taken from the same file at ares v134. Its script works the same way. Review
the conditions of the multi-line IDs in `uses_rumble` by hand.

```sh
curl -fLo /tmp/nintendo-64-v134.cpp https://raw.githubusercontent.com/ares-emulator/ares/v134/mia/medium/nintendo-64.cpp
python3 -I tools/catalog/rumble_games.py /tmp/nintendo-64-v134.cpp
```

The memory requirements and controller accessory recommendations in
[`pinch64-host/src/cartridge.rs`](../crates/pinch64-host/src/cartridge.rs)
have one cleared record each in
[HARDWARE_RESEARCH.md](HARDWARE_RESEARCH.md#automatic-hardware-configuration-research).
The validator below checks that each table's version matches its section's
link, that keys are strictly ordered and unique, and that every accessory
entry recommends something. Each table's keys and its section's record digests
must be the same set, with one identity per record and no aliases. Each
section states the SHA-256 of its table's canonical keys and values, so a
changed recommendation fails until the section is updated; review the value
against its record by hand. The validator prints the catalog in canonical
form. CI runs it offline on the checked-in files. To reproduce the keys from
the pinned inputs, add `--images DIR` with local release assets or lawful
retail images in any byte order. It reports each record as reproduced or
absent by digest and title, never by file name, and checks the documented
size. Keep reports for private images local.

```sh
python3 -I tools/catalog/hardware_catalog.py
python3 -I tools/catalog/hardware_catalog.py --images DIR
```

Choose a representative retail case for each meaningful mechanism, such as a
verified Pak save workflow, required expanded memory, or a matched revision
pair with changed rumble behavior. Use the [research cases](HARDWARE_RESEARCH.md#representative-revisions-and-modes)
to select exact local identities and evidence boundaries before freezing the
cohort. Test later hardware in its own expansion package. Existing broad CI
and local or scoped release experiments cover these checks without a per-title
CI matrix or private release fixtures in the repository.

### Validation cohorts

Choose a small default cohort and add a title, revision or mode when it exercises
a distinct failure or risk. An issue report nominates a scenario. Hardware
measurements, independent cases and matching source establish the relevant
expectations. Confirm the scene and content revision before locking a case.
The examples below describe workloads to investigate.

| Workload and scenario | What to compare and why |
| --- | --- |
| Super Mario 64, boot through a first star and cold reload | Normal boot and baseline 3D/input, EEPROM-backed progress and deterministic continuation. Use [matching source](https://github.com/n64decomp/sm64/blob/master/src/game/save_file.c) to isolate guest behavior. |
| Ocarina of Time, inventory and resume. Majora's Mask, a save/reload and Lens of Truth scene | Repeated OoT inventory transitions exercise first-use/stall behavior. Majora's Mask adds FlashRAM and a depth-sensitive effect. Check native effects and persisted progress independently. [OoT report](https://github.com/libretro/mupen64plus-libretro-nx/issues/665) · [MM FlashRAM source](https://github.com/zeldaret/mm/blob/main/src/code/sys_flashrom.c) · [Lens scenario](https://github.com/Zelda64Recomp/Zelda64Recomp#fully-intact-n64-effects) |
| Mario Kart 64, a local split-screen race and distinct reconnects. Perfect Dark, an Expansion Pak mode and Mauler/cloak scene | Multiple ports, independent analog input and split-screen output. Perfect Dark adds memory configuration and depth/blending interactions. [Mario Kart source](https://github.com/n64decomp/mk64) · [Perfect Dark source](https://gitlab.com/ryandwyer/perfect-dark) · [Depth report](https://github.com/gonetz/GLideN64/issues/973) |
| Pokémon Snap, take, judge and reopen a photo. Pokémon Stadium 2, base game with a separate accessory case | Framebuffer/readback effects with an observable gameplay result in Snap. Keep Stadium 2's Transfer Pak save ownership and GB modes scoped separately from the base game. [Snap reports](https://github.com/gonetz/GLideN64/issues/2492) · [Transfer Pak protocol](https://n64brew.dev/wiki/Transfer_Pak) · [Stadium workflow precedent](https://github.com/GamesExObscura/simple64X#controllers-and-paks) |
| Rogue Squadron or Indiana Jones, first loaded scene after the intro | Use one initial Factor 5 RSP/custom microcode workload. Compare command delivery, sync, scene progression and audio independently. Expand only when a different mechanism earns it. [Historical ares report and follow-up](https://github.com/ares-emulator/ares/issues/32) |
| International Superstar Soccer 2000, matched NTSC/PAL low/high modes. Donkey Kong 64, new game and intro | Compare VI cadence, game progress, sound and high-resolution mode on console where available. DK64 is a timing/Expansion Pak scenario with mixed historical findings. [ISS timing report](https://github.com/ares-emulator/ares/issues/2342) · [DK64 follow-up](https://github.com/ares-emulator/ares/issues/1652) |
| Resident Evil 2, first camera/scene transitions with declared expansion setting | Assess VI mode changes and native versus added slowdown. Reproduce the same scene on hardware before classifying a slowdown as a defect. [Scene discussion](https://github.com/ares-emulator/ares/issues/705) · [VI research](https://n64brew.dev/wiki/Video_Interface) |
| A pinned B3313 build or another redistributable patch against its specified base, plus libdragon homebrew | Exercise unfamiliar identity, modified memory/performance assumptions, and normal boot without title exceptions. Use the suspected hardware mechanism only after validation. [B3313 report](https://github.com/gopher64/gopher64/issues/1170) · [libdragon](https://github.com/n64brew/libdragon) |

GoldenEye is an alternate irregular-cadence or split-screen workload if it adds
coverage beyond Mario Kart/Perfect Dark. Jet Force Gemini's historically fixed
[crosshair case](https://github.com/gonetz/GLideN64/issues/2653) is an alternate
effects regression. Keep World Driver Championship, Conker, Earthworm Jim 3D and
Knife Edge as expansion candidates. Select an exact scene and establish the
additional behavior before promoting one into the release cohort. [ares library
reports](https://ares-emu.net/compatibility/nintendo-nintendo-64) help locate
observations, with the recorded build and test scope controlling their use.

Keep commercial validation alongside independently authored, redistributable
CPU/RSP, cache/translation, IRQ/DMA and bus-contention tests. Start with the
relevant [nemu64-test](https://github.com/thelemmy/nemu64-test),
[libdragon](https://github.com/n64brew/libdragon) and existing Pinch64 cases.
Verify exact fixture provenance and completion under the
[dependency policy](DEPENDENCIES.md). Cover relevant CIC/region, 4/8 MiB,
EEPROM/SRAM/FlashRAM and Joybus variants using focused cases. Use
[N64brew hardware research](https://n64brew.dev/wiki/Joybus_Protocol) and
[controller measurements](https://n64brew.dev/wiki/Controller) where applicable.

Compare native RDP results for framebuffer reads and feedback, texture
addressing/filtering, depth, blending, coverage, and VI scanout including
interlace, filtering and mode changes. Rendering effects such as fog, shadows
or motion blur should be reduced to the operations used by the scenario. Follow
with a valid rendered game scene and an output check. Use Angrylion or
paraLLEl-RDP comparisons for relevant effects and flag shared implementation
lineage. A same-renderer comparison is useful for integration differences.
Use hardware-derived or independently authored expectations for correctness.

Record inputs at defined guest observation points. Compare a clean repeat and
restore/continue at a boundary with unfinished work when applicable. Check
canonical state and emitted video/audio separately. Run sustained scenarios for
buffer stability, pacing and data integrity on the scoped host paths. Use the
same content and input on both released adapters for shared behavior, with
adapter-specific checks for presentation, device events and persistence.

For an optional metadata experiment, pair a researched exact revision with a
modified or held-out workload lacking a map. Use the latter's ordinary path
and independently established expectations. Good hypotheses include a rare RSP
or synchronization case in [Wonder Project J2](https://github.com/gopher64/gopher64/issues/1427),
if the selected revision has little usable research. Verify scope first. Rogue
Squadron and Conker now have research that can assist their difficult paths.
Prefer their custom microcode, compression or overlay coverage when it adds a
mechanism missing from the current cohort. Banjo-Tooie can add an unfinished
AI DMA restore boundary. [Ecosystem evidence](ECOSYSTEM.md#primary-source-comparison)
records these candidates and their limits. No expanded title matrix is required.

### First PC beta corpus

These public cases are the regression set for the first PC beta. Each row is
a failure mechanism that beta play depends on. The last column names where
the expectations come from. Values taken from another emulator are marked,
because they show agreement with that emulator and not with a console. The
table names the main ones. Single details elsewhere also follow another
emulator, as the comment beside each says. When a fix changes one of these
mechanisms, extend its row's targets. Add a row for a mechanism that no row
covers, not for each game.

The core entries name test targets or modules in
[`pinch64-core/tests`](../crates/pinch64-core/tests). Each directory with
`main.rs` builds one test binary. Run all controller checks with
`cargo test --locked -p pinch64-core --test controllers` or just the
Transfer Pak cases by appending `cartridge_transfer_pak::`.

| Mechanism | Test targets and modules | Expectations from |
| --- | --- | --- |
| Integer and floating-point arithmetic | core: `generated_integer`, `integer_overflow`, `reference_hi_lo`, `reference_shifts`, `generated_cop1`, `reference_cop1_computation`, `console_cop1_hashes` | NEC VR4300 manual, IEEE 754, recorded console divisions and COP1 hashes. Emulator: ares for some shift, division and overflow operands |
| Address translation, exceptions and interrupts | core: `reference_tlb`, `cop0_tlb_exceptions`, `cop0_address_error`, `cop0_interrupts`, `cop0_timer` | NEC VR4300 manual, nemu64-test cases |
| Cache visibility and replaced code | core: `reference_dcache`, `reference_icache`, `generated_memory` | NEC VR4300 manual, a separate cache model, nemu64-test cases |
| Generated CPU and RSP code | core library tests under `reference::native` and `rsp::blocks` | Agreement with stepped execution. The other rows check stepped execution itself |
| CPU, memory and RCP timing | core: `dpc_counters`, and the library tests under `boot::tests`, `dp::`, `rsp_pipeline::`, `rsp::issue_timing_tests` and `sp_dma::` | Accu64 and N64Research console captures, N64brew, nemu64-test cases. Emulator: CEN64 for the base uncached access and fallback data-cache fill, ares for the fallback write-back, RSP scalar stalls and operand tables, and some DP status and FREEZE rules |
| DMA order, partial transfers and device interrupts | core: `pi_dma`, `pi_sram`, `sp_dma`, `sp_interrupts`, `cartridge_ai` | N64brew, recorded PI DMA captures, nemu64-test cases. Emulator: ares for open bus, paired SP interrupt commands and 32 KiB SRAM aliasing |
| RSP programs and their DMA | core: `rsp_reference`, `rsp_dpc`, and the library tests under `rsp::` and `rsp_vector::` | SGI RSP guide, N64brew, nemu64-test cases. Emulator: ares for a frozen XBUS fetch |
| RDP color, texture, depth and coverage | every target of `pinch64-rdp` except `device_selection` | N64 programming manual, N64brew, hand-computed pixels. Emulator: angrylion-rdp-plus for texture filtering, mirror and clamp order, indexed and intensity texels, 2-cycle texel selection, LOD tiles and fractions, unblended full coverage, stored coverage and the stored Z layout |
| Framebuffer feedback and readback | core: `rdp_deferral`, `hidden_rdram_writes`. host: `cartridge` with `rdp`. headless: `cartridge_run` with `rdp` (`scene`, `coverage_restore`) | Scene geometry and the programming manual, the CVR1 console matrix. Emulator: ares for hidden bits, angrylion-rdp-plus for scene coverage. Scanout placement in the two scenes is only a consistency check |
| VI timing and scanout | core: `cartridge_vi`. rdp: `vi_scanout`, `vi_filters` | N64brew, libdragon presets, Accu64 for field start. Emulator: ares for register widths, the line counter and interlaced interrupts, angrylion-rdp-plus for filter arithmetic, which paraLLEl-RDP was written against |
| Boot, CIC, region and Expansion Pak | core: `cartridge_ipl3`, `ri_controls`, and the CIC, PIF and save-board tests in `boot::tests` | Published CIC checksums, N64brew, unmodified libdragon boot code. Emulator: ares for board chips, country codes and some RI reads, mupen64plus for the X105 challenge and IPL2 handoff values |
| Saves and accessories | core: `cartridge_eeprom`, `cartridge_flashram`, `cartridge_controller_pak`, `cartridge_controller_ports`. host: `sync_failure`, `full_disk` | N64brew, libdragon and libultra drivers, saved bytes after a cold start. Emulator: ares for some Joybus and unaligned FlashRAM transfers |
| Save states | core: `snapshot_bytes`. host: library tests under `cartridge::restore_tests` | The same program continuing without a restore, and authored pixel, save and PCM values |
| Homebrew and modified games | headless: `cartridge_run` (`homebrew_`) | Pinned libdragon programs, a patch made by Floating IPS |

**Run it.** One [CI](../.github/workflows/ci.yml) run with every native job
executed covers every row except the double subnormal hashes and the compiled
RSP scenes described below. A green `Required` whose native jobs were skipped,
as on a documentation change, covers none. To repeat the rows on an x86-64
Linux host with the [renderer inputs](DEVELOPMENT.md#parallel-rdp-fixtures):

```sh
cargo test --locked -p pinch64-core
cargo test --locked -p pinch64-core --features native-cpu,native-rsp --lib --test cartridge_ipl3
cargo test --locked --release -p pinch64-core --test console_cop1_hashes -- --ignored
cargo test --locked -p pinch64-rdp -- --nocapture
cargo test --locked -p pinch64-host --features rdp,native-cpu -- --nocapture
cargo test --locked -p pinch64-headless --features rdp,native-cpu --test cartridge_run -- --nocapture
cargo test --locked -p pinch64-headless --features rdp,native-rsp --test cartridge_run -- --nocapture
```

CI doesn't run the third command, the only console check of double subnormal
operands, or the last one with the renderer. `full_disk` is ignored without
its small tmpfs, so follow the "Fill a small disk" step in the workflow. Two
long sweeps of generated code are also ignored here and run in the Arm64 job.
Repeat the rendered commands with `PARALLEL_RDP_ALLOW_EXTERNAL_HOST=0` for
mirrored RDRAM.

`--test TARGET` fails when the target is missing. A name filter that matches
nothing and a target whose tests are all ignored both exit successfully, so
check that the log names a passing test for each library path and name prefix
in the table.

Then run the [nemu64-test ROM](#nemu64-test-baseline) from the same source.
Build headless as below and walk the ROM with `--engine reference` and
`--engine native`. That covers the exact engine, which rooms and libretro use.
The fast engine, which games in the packaged player use, has
[its own tests](../crates/pinch64-core/src/reference/fast/tests.rs), and a
[wide check of games](DECISIONS.md#condition-for-switching-it-on) comes before
the beta.
Both use compiled RSP blocks. The walk doesn't record those blocks, so also run its ROM once and
require them:

```sh
cargo build --locked --release -p pinch64-headless --features rdp,native-cpu,native-rsp
target/release/pinch64 cartridge run \
    /tmp/nemu64-test/target/mips-nintendo64-none/release/n64-systemtest.z64 \
    --fields 6000 --expansion-pak --is-viewer --until-output "Finished in" \
    --render --require-rsp-segment --format json
```

**A complete run** has all of these:

- every target, library path and name prefix above present, with passing tests
  and no failures
- `stress_hashes_match_the_console` and
  `a_full_disk_keeps_the_committed_save_and_its_recovery_copy` passed, not
  ignored
- the Vulkan device and both RDRAM modes named in the rendered logs
- every nemu64-test entry equal to `baseline.json`, with no skips
- nonzero `native_retired` in the native CPU walk
- the RSP block run exits 0, its output says `Failed 0 of 4742 tests`, and its
  `rsp_blocks` has nonzero `compiled` and `segment_calls`

Anything missing leaves its row open.

**What it does not settle.** These points have no console recording here:

- The rules marked as coming from an emulator, above all texture
  filtering, the base CPU memory costs, and the VI line counter, interlaced
  interrupts, filter rounding and gamma table.
  [#1421](https://github.com/boburning/pinch64/issues/1421) lists the console
  captures that would settle VI filtering and some of the timing.
- [The 32-bit VI dither filter](https://github.com/boburning/pinch64/issues/1315)
  and [color and depth in the same memory](https://github.com/boburning/pinch64/issues/1414).
- PI DMA between unaligned RDRAM and a save chip.
- [An RSP yield inside a second microcode](https://github.com/boburning/pinch64/issues/1688),
  which freezes one Japanese game here and in ares.

Software Vulkan does not qualify a GPU driver, and none of this replaces
play on a delivered package. Private game runs stay out of the corpus.

### Save-seeded scenes

Use an ordinary cartridge save or Controller Pak when it shortens access to a
named compatibility, performance or regression investigation. Choose the next
scene by the active engineering question and available matching media. Use the
[recommended A–D tiers and numbered order](SAVE_FIXTURES.md#recommended-development-order)
to choose between similarly useful, ready cases; move a later case forward when
the affected behavior warrants it. Retain
fresh-start routes when they exercise the event under investigation; an advanced
save can skip that event. This work starts on runnable M2 slices under
[M5-01/#38](https://github.com/boburning/pinch64/issues/38) and
[M5-02/#39](https://github.com/boburning/pinch64/issues/39).
The [source reference](SAVE_FIXTURES.md) retains the researched title mapping,
pinned candidates, preparation identities and holds.

For an active scene:

1. Retain the pinned source, original and prepared hashes, exact archive member
   and any conversion recipe. Keep the source's region, revision and progress
   claims separate from observed behavior. Preserve holds and unknown progress;
   matching capacity alone does not validate a save.
2. Bind the prepared bytes to the exact local ROM and effective configuration,
   including memory, accessories and controller topology. Preserve originals
   and use isolated writable copies. The investigating agent owns preparation
   and navigation through the existing production interfaces.
3. Use the [cartridge runner](#headless-cartridge-field-runs), existing
   [input scripts](../crates/pinch64-desktop/README.md#automation) or
   [session control](../crates/pinch64-desktop/README.md#agent-control) to record
   a bounded route and meaningful expected observation. Reuse
   [benchmark comparisons](../tools/bench/README.md) for matched performance
   questions. Report missing prerequisites and preserve the first useful failure
   reproduction under its existing behavior owner.
4. Append actual scoped observations to the [compatibility inventory](compatibility.json).
   Distinguish save recognition, scene completion, newly persisted progress and
   performance. Source availability, prepared bytes and loading an advanced slot
   do not establish a playthrough to that progress. Keep private media and
   captures out of shared evidence under the existing publication rules.

A persistence claim uses the [normal-writer and cold-return procedure](#agent-control-and-reproduction-qualification).
A rendering or performance scene need not independently qualify that workflow.
Reuse existing persistence tests and player evidence. The
[SDL cold-return scenario](../crates/pinch64-desktop/README.md#reproduce-a-save-across-cold-launches)
provides a public example with a deliberate progress mismatch.

Add a preparation helper or control extension when repeated setup, identity
mistakes or a missing action obstructs an active consumer. A general catalog,
preparer, new case schema or foreign-state importer is not a prerequisite.
Investigate a foreign state for a named useful scene in its compatible source
emulator; it is not a Pinch64 checkpoint. Keep long/private runs outside ordinary
PR CI. A researched title list guides candidate discovery, without requiring a
whole-list or save-medium qualification matrix before other work can proceed.

### Paired input and timing diagnostics

For the [fn64 follow-through](IMPLEMENTATION_PLAN.md#fn64-follow-through),
use existing session observations and isolated copies of the same initial
progress. Start with a known objective such as the Tetris 64 row clear.
Replay with one decisive press withheld. Check identical output up to the
first differing guest read, then the expected board change within a declared
window. Repeat later in a longer route if the symptom is lost control.
Distinguish an unsampled press, earlier divergence, an insensitive scene and
a timeout. A moving menu can respond too. Only the named objective earns
[gameplay evidence](#compatibility-evidence-levels).

For a timing suspect, count events in complete windows of modeled guest ticks
independent of the device being checked. For example, derive expected VI
cadence from the programmed mode and video clock. Split at mode changes and
account for phase and interlace. Compare fresh controller reads against the
same scripted workload, allowing zero or multiple polls per field. Treat that
comparison as a clue unless independently specified. Record source, units,
tolerance, missing observations and partial windows. Test a lost event even
when both engines agree. Check instrumentation on/off for unchanged guest
results and measure host cost. Keep counters opt-in, bounded and out of saves.

Group local reports by subsystem, operation and first divergent effect.
Preserve the preceding successful boundary, build, effective configuration,
actual backend, fallback reason and scenario. Separate unsupported behavior,
expected hardware behavior, harness failures and missing evidence. Confirm
a suspected shared cause with a reduced case, then rerun affected and
unaffected controls. Count distinct revisions separately from retries and
byte-order aliases. Keep private traces local and publish cleared results
through the existing inventory using the rules below.

### Track compatibility changes

Match content, scenario, intended backend and equivalent host/configuration.
Report regressions over the matched attempted reruns. If the candidate fails to
boot, times out or loses previously demonstrated required backend execution,
count that loss even when downstream pixel or timing comparisons are
unavailable. Report unexecuted or externally unavailable reruns, unavailable
downstream comparisons, newly covered cases and remaining failures separately.
State what changed if the cohort changes. A lost evidence level, new required
override, degraded mode or new risk to progress needs a linked reproduction,
ownership and a release disposition. Preserve a reduced case with independent
expectations where practical. Ordinary CI runs focused tests and bounded
reproductions. Review a risk-based release sample across the qualified hosts,
with long or private game runs outside required per-PR CI.

## Multiplayer qualification

Apply the [multiplayer contract](MULTIPLAYER.md) to the actual released
configuration. Record whether a result covers local play, frontend-owned
netplay, standalone delay or standalone rollback. Record player count,
participants/ports, title/build and normalized cartridge identity, accessory
configuration, exact frontend and core/renderer/backend versions, actual
renderer memory mode, driver, OS/device, network profile, settings, and proof
that the purported mode and execution backend ran. Scope headline claims to
the tested envelope.

### Virtual controllers

Use the desktop's [agent control](../crates/pinch64-desktop/README.md#agent-control)
for multiplayer and input scenarios that need no physical controller. Its SDL
virtual pads go through the desktop's own SDL discovery, port assignment,
mapping and polling. They do not exercise the OS device path, a physical
USB/Bluetooth pad, hardware latency, another frontend or Android input. Report
those separately. A `--record` made under control is mapped N64 input: its
replay checks deterministic guest behavior, not host input handling. An OS-level
virtual device, such as the Linux uinput pads of
[`tools/virtual-gamepad`](../tools/virtual-gamepad/README.md), covers the OS device-discovery path. Driving an
external frontend such as RetroArch with them is not qualified yet.

### Rollback reference

`pinch64 cartridge rollback IMAGE --fields N --input SCRIPT --late PORT=K`
runs a controller script the way a rollback session would. Each late port's
entry for a request becomes known K requests later (1 to 15). Until then the
session predicts the port's last known state, or a resting controller before
it knows any. A late port's occupancy is agreed before the session, so a
script that connects or disconnects it is refused. When an entry contradicts
the state a request ran with, the session restores the latest in-memory
checkpoint at or before that request and runs again up to the frontier. After
the last request every entry is known, and the remaining predictions are
repaired. Checkpoints are full `CartridgeSnapshot`s taken before each request
in the window, or every Nth request (below), with the renderer's continuation
under `--render`. Each field
reports the [replay trace](#headless-cartridge-field-runs) line of its last execution,
`replayed` when that execution was a replay, and
`confirmed` when the entries known at the end confirm every state it ran
with. A complete session (`complete`, exit 0) has every field confirmed and
reports exactly the trace of `cartridge run --replay-trace` on the same
script, except that under `--render` a replayed field has no picture
(`-`). Nobody sees a replayed field, so the session waits for none of its
scanout. The renderer still publishes every RDP result the guest can
observe and submits the scanout, so the VI history and later pictures
continue exactly. `--replay-pictures` waits for replayed fields' pictures
too, and the trace then matches exactly. A halt stops the session; `halt.speculative` says the halting
request ran on a prediction, so the confirmed timeline may not reach that
halt, and later fields are missing. `rollback` counts rollbacks and
replayed requests, the capture attempts at boundaries without a checkpoint
(`checkpoints_unavailable`: while RDP output is pending, after a render
halt, or when the renderer cannot give its continuation), and the encoded
size of the latest checkpoint, and gives p50, p95 and maximum host times for
checkpoint capture, restore, first executions and replays. Each capture
allocates a new checkpoint; retained memory, allocations and GPU waits are
not yet measured separately. It runs the reference CPU engine unless a
build with `native-cpu` is given `--engine native`: the native engine then
starts a new timeline after every restore (`NativeCpu::restart`, which keeps
only guarded resident blocks), and `native_cpu` reports its generated-code
retirements over all timelines, those by blocks kept across a restart, and
the restarts. A test with an input-dependent loop that generated code runs
checks that such a session reports the reference engine's plain trace,
with generated code running replays as well as first executions. In an
`rdp` build, a rendered session on the native engine with `--replay-pictures`
must also report the reference engine's plain pictures when generated code
computes the colour
each RDP list leaves for the next, so restores take back the renderer's
predicted state and the engine's timeline together.

The session holds each request's audio and the save bytes after it until
that request and every earlier one are confirmed, then publishes them once,
in request order. `published` gives the number of published requests, the
frames and digest of the published PCM (the plain run's `audio` for a
complete session), and the digest of the published save with the number of
published requests that changed it. The save is the board's committed
bytes; a pending flash or EEPROM operation is not shown. `--save-out` writes
that save, so a halt on a prediction writes the save as of the last
confirmed request, and a failed write exits 1 even when the session is
`complete`. A failed repair publishes nothing after it.
`--checkpoint-every N` (1 to 64, reported as `rollback.checkpoint_every`)
keeps a checkpoint before every Nth request only, so a repair may start
before published requests and run them again. Their outcome, end time and
effects are compared with what was published (`rechecked_requests`) and
never published twice; a difference stops publication and fails the
session, and `--save-out` still writes the save published before it.
`--rumble-pak` and `--port-rumble-pak PORT` (2 to 4, repeatable) boot
with a Rumble Pak on port 1 or that port, as for `cartridge run`.
`published.rumble` gives, per port, null or the motor state and the
`on_requests`, `first_on` and `last_on` counts of the plain run's `paks`
entry, from published requests only, so a motor command made on a
prediction that a repair undoes never reaches it.
`--controller-pak FILE` and `--port-controller-pak PORT=FILE` (2 to 4)
mount a copy of a 32 KiB card, as for `cartridge run`; one Pak per port.
`published.controller_paks` gives, per port, null or the card's `sha256`,
how many published requests changed it (`changes`) and the last of them
(`last_change`), counted from 1. Each `--pak-out PORT=FILE` writes that
port's published card to a new file, which is never replaced. A card goes
only to its own port's file, so each port's owner keeps their own progress,
and `paks_written` reports each port's write. After a halt on a prediction
or a failed repair, `--pak-out` writes the card as of the last published
request, as `--save-out` does.

`--delay` runs the same script as a delay-only session: every port's entry
for request `j` applies at request `j + D`, with `D` the greatest `--late`
(`mode` `delay`, `input_delay` `D`), and connected ports rest before the
first. Nothing is predicted, checkpointed or rolled back, so its trace is
that of a plain run of the script with every entry `D` requests later. The
late-port occupancy rule still applies, and `--checkpoint-every` is refused.
Transport, peers and live audio and rumble delivery are not part of either
mode; see [Multiplayer](MULTIPLAYER.md#measure-rollback-before-optimizing).

Before the session, `--contract-out FILE` writes this peer's session
contract (`pinch64_host::session`): the core's snapshot schema, the host
build (`pinch64-host`'s sources and features, with the renderer boundary's
Rust sources in `rdp` builds), the render setting, the renderer build
(`none`, or the SHA-256 of the native sources the renderer was compiled
from after the pinned patches), the CPU and RSP engines, what the core
resolved from the image, the canonical SHA-256 of the image that boots,
each `--patch` file's SHA-256 in order, the cheat codes (always `none`
here), the script's `start boot` line
(memory, EEPROM mode, save, clock and each port's Pak by content), the
ports connected at the first request, and the timeline: `predict`, or
`delay D` under `--delay`. `--join FILE` reads another peer's contract
and refuses to start (exit 1, startup stage `contract`) unless every line
is equal, naming each difference on stderr.
Two patch sets that give the same bytes still differ. The host line counts
the features Cargo resolved for that build, and a workspace build can
enable more than one package alone, so peers build the same way. The
compiler, the
adapter that supplies inputs, and the Vulkan device and driver are not
identified.
Output format, paths, host rumble delivery and, when peers predict, each
peer's lateness are its own. A test checks that equal peers join with
different lateness and that peers with another memory choice, Pak, save,
connected port, patched image or header, patch set or delay are refused
with the matching reasons, as is a contract from another host or renderer
build; an `rdp` build also checks that a rendered session names its
renderer and is refused by a peer that does not render.

`--interrupt` ends the session as a lost connection would: the late
ports' entries after the last request never arrive, so its predictions are
neither repaired nor published (`interrupted` true, `complete` false). It
exits 0 when every request ran, every published request that ran again
matched and every output was written.
`--recovery-out FILE` writes the session's recovery point: the machine as
of the last published request and this peer's contract. When later requests
ran on predictions, the session first restores the latest checkpoint at or
before that request and runs the confirmed requests to it again on its
engine. Each must give the effects it published, or the recovery file is
not written. That restore and those runs count in the `restore` and
`replay_request` timings, `rechecked_requests` and the native engine's
`restarts`, not in `rollbacks` or `replayed_requests`.
`--resume FILE` boots as the original session did, refuses (startup stage
`resume`) unless the contracts are equal, restores the state and runs the
script from the next request to `--fields`, which counts from the
session's first request. Lateness and checkpoint spacing may differ.
`resumed_after` gives the requests before the resumed one. Field `index`
values and `published.requests` continue from there. What is published
starts from the restored save and Paks. The file starts with the line
`pinch64-session-recovery 1`, then `requests N`, `contract LENGTH` and the
contract text, then the snapshot bytes, which restore only in the same
build. A test interrupts a session with ports two to five requests late
after 16 requests, checks that it publishes the plain run's save after the
11 confirmed requests, and resumes it to 32 requests with other lateness,
at checkpoint spacings 1 and 4. The resumed trace and save must equal the
plain run's. A native-cpu build also runs it on the native engine, but
that guest retires no generated native code, so it exercises the engine's
selection and restarts only.
Another memory choice, too few `--fields` and a damaged file are refused.
A rendered test interrupts a session whose RDP lists carry their colour to
the next, at checkpoint spacings 1 and 3 (the latter reruns confirmed
requests on the renderer), and its resumed pictures must continue the plain
run's, both when the first resumed request is predicted right, so its
picture comes from the renderer the recovery file rebuilt, and when a
misprediction repairs it at once. Resuming it without `--render` is
refused.

Authored tests compare four lateness layouts, including several seats for
one participant, with the plain run on a guest that folds every poll reply
into RDRAM, the framebuffer and queued audio, with and without the
renderer, and one layout on a guest whose picture comes from the RDP. A
second RDP guest fills one row at a time in the fill colour that the
previous list left in the RDP, then sets a colour taken from ports 1 and 2,
so a restore that keeps the predicted renderer state changes later rows;
two layouts must still match the plain run's pictures. A session that
skips the restore fails them. Another guest halts on one
input combination, to check speculative and confirmed halts. Each layout's
published audio must equal the plain run's. A guest that writes its digest
to SRAM after every poll must publish the plain run's save, and the halting
guest, which writes its poll replies to SRAM, must publish the save of the
plain run up to its last confirmed request, and a confirmed halt must
publish the plain run's effects including its own. With a checkpoint before
every fourth request, published requests run again and must match. A delay
session must report the plain run of the delayed script, with its audio and
save, and no checkpoint or rollback. A guest that writes a late port's
button byte to port 2's Controller Pak after every poll must publish the
plain run's card with the expected number of changes, and write it to port
2's file only, while port 1's unwritten card goes unchanged to port 1's
file. The halting guest also writes port 1's buttons to port 2's card, so
the card it writes after a halt on a prediction must be the plain run's up
to its last confirmed request. The Rumble Pak guest checks motor
publication the same way. The tests do not cover a repair that fails, a
published request that runs again differently, a card whose bytes depend
on its earlier contents, or Controller Paks in a delay session.

### Network rooms

`pinch64 cartridge room` (headless builds with `--features room`) plays a
script with another process through [`pinch64-room`](MULTIPLAYER.md#two-player-rooms):

```sh
pinch64 cartridge room --host 192.0.2.7:0 --invite-out room.invite \
  --guest-port 2 --delay 3 --fields 900 --input host.script game.z64
pinch64 cartridge room --join room.invite --fields 900 --input guest.script game.z64
```

Each side reads only its own ports from its script and reports every
request's [replay trace](#headless-cartridge-field-runs) line. The
independent expectation is one `cartridge run --replay-trace` of both
scripts merged, with every entry the delay later and the connected ports at
rest before that. JSON reports also give why the other player left, the
first request (counted from 1) with its controllers at rest, and the longest
wait for its entry. A run stops with a `problem` where the two machines no
longer [match](MULTIPLAYER.md#two-player-rooms). Requests run as fast as both machines allow, so this
says nothing about play at real time. The invitation file admits its
reader. Keep it out of logs and delete it afterwards.

The authored tests compare both processes over loopback with the plain run
for several seat splits and delays 1, 2 and 15, each with other states
scripted on the ports that are not its own, with a guest that leaves early,
and with RDP work under `rdp`. The crate's own tests cover lost, repeated
and reordered datagrams, pauses under them, wrong invitations, differing
contracts, and datagrams no player sends. A link that is cut twice for
longer than a connection lasts comes back for the guest alone, and no entry is
lost. They also cover a
player who knocks without an invitation, is let in, turned away, gives up or
is overtaken by the invited one, a computer between two players that passes
on their numbers, one that tries for a code that fits, and rooms that are
announced, found and gone again over the loopback interface, and the delay
that a host takes over a way that is 0, 30 or 250 ms long. An invitation
with silent, unusable and other computers' addresses leads to the host all
the same, and a host for both kinds of address takes guests over each; the
IPv6 part needs `::1` and must run in Linux CI. They do not cover two
computers, a real network's multicast or IPv6, a Pak, or a halt.

For [rooms with more computers](MULTIPLAYER.md#rooms-with-more-computers),
the crate runs a model of a host with one to three guests over links that
lose, repeat and reorder datagrams, with pauses, restarts, a guest who leaves
and a machine that differs. Everybody who stays must get the controllers of
one merged plan for every request. Loopback tests repeat the main cases over
real connections.

The [player service's room
tests](../crates/pinch64-player/src/player/room_tests.rs) run two whole
players in real time over loopback, without a renderer. Both must record the
same controllers for every request, also from a second gamepad on one of
them, and the same machine after every sixteenth, and a separate machine given those controllers must match. One
test changes the buttons that a single machine sees, and both players must
stop at the same request. Restarts by either player, in play, from a pause and
alone, must match a new machine for each start. They also cover refused
actions, another game, a patched game with the same, another or no patch, the host's cheats and save across a restart, progress that the host keeps for the next room, on the cartridge and on a Controller Pak, giving up on either side, a player who asks to come in
without an invitation, a host that was asked ten times, a stalled player,
pauses that either side starts and ends, one who leaves, a link that is cut
in play and in a pause until it is back or one goes on alone, a game that
is writing to its Pak when asked to restart, one that is slow for each of the
reasons that the players can tell apart, and a game that halts. One runs four
players, three of them guests: a guest who gives up before the game, a knock and
invitations, a pause, a restart, a cut link that comes back and one that the
host gives up, a guest who leaves and then the host. On December 23, 2026 (Linux x86-64 container, 4 vCPUs,
release build), two players of the authored guest kept 59.8 requests a
second at delays 0, 1 and 3, and two of a private commercial game rendered
on lavapipe matched for 1,107 requests at 24 a second, all that the
container's CPU could draw. The comparison of the machines was tried with
that game and the headless command, rendered on lavapipe with delay 2: no
alarm in 2,300 requests that reach play, and none for single bits of RDRAM
or one-request button changes that the game never acted on. Six requests of
other input on one side, in a menu and in play, were noticed within three
requests of the first, and both sides stopped at the same one. Real-time play with rendering at full speed and
audible sound have not been observed.

For [room progress](../crates/pinch64-player/src/progress/together.rs),
check the span of a Pak save when both allocation tables agree but the
game has yet to add the new note. A first save and a replacement must
both hold off a restart. Check a change just before the quiet period
ends, immediate restart with the finished note, and a deletion left
alone for the whole period. The [Free64Doom route](HARDWARE_RESEARCH.md#free64doom-v023)
also exercises the actual guest write sequence.

For room history, save once, then pause during several parts of the next
save. Reopen the room and compare both the last confirmed bytes in the file
and the earlier recovery copy. Check 599 and 600 unchanged requests, late
confirmation across a restart, a change that reverts before publication
and a failed write. Pauses themselves must add no requests.

The [Slint player's room tests](../crates/pinch64-slint/src/app/room.rs)
drive the panel and the menu over a room with observations made for the
test. One of them, on Linux with a Vulkan device, has two whole players
host, cancel, refuse another game, compare a code, turn away, let in, play
with a renderer, pause, resume and leave in one process. On the same day, two release players on one X11
desktop hosted, copied and pasted the invitation, joined, showed the same
picture, refused another game and went on after one left. Their profiles
kept only the window's place and a screenshot. A gamepad in that menu was
tested without a device. Wayland, Windows, macOS and a screen reader were
not tried there. On December 24, two private commercial games, one that saves
on its cartridge and one on a Controller Pak, each kept a setting that was
saved in a room for the next room, on both screens. Two such players whose
link went through a relay that stopped passing anything went on when it did so
again, and once one had gone on alone, the other was told. On December 25, two
release players on two X11 desktops, each with Orca, hosted, failed to host and
to join, let in, paused, lost and regained the link, copied progress and ended.
Each result was spoken once. NVDA, Narrator and VoiceOver were not tried.

On December 26, 2026, four release players ran on one 4-vCPU container, each on
its own X11 display and in its own network namespace, joined by one invitation
over a simulated network. The packaged player check's guest kept its speed with
8 ms of delay each way, 3 ms of jitter and 1% loss. A pause, a cut link that the host
gave up, and the host's end showed on every screen what the
[README](../crates/pinch64-slint/README.md#three-or-four-computers) says. In a
private commercial game, four people's race went on alike on all four screens,
also after one link was cut for some seconds, with no difference found. It ran at
about a fifth of its speed, because all four drew it on that CPU. Physical
computers, Windows, macOS and a screen reader were not tried with more than two.

Both player packages require the semantic UI test for closing a room with
unsaved progress. It supplies the room's observations and checks a double
click, cancellation, a successful save retry and deliberate confirmation.
The separate integration test opens two rendered games, causes a save
conflict and sends window close events. It runs in Linux CI. The hosted
Windows runner has no Vulkan device, so the test is marked ignored on Windows.
On a Windows machine with Vulkan, run it explicitly from the repository root.

```powershell
cargo test --locked -p pinch64-slint --features player --bin pinch64 -- app::room::tests::closing_the_window_asks_or_tells_before_progress_is_lost --exact --ignored --nocapture
```

Check that the named test passed. An explicit Windows run fails if the
renderer cannot start.

### Focused regression cases

- Author a redistributable guest that reads all four separate digital/analog
  patterns and port presence, including two controllers for one seat. Poll
  each port multiple times around a guest interval, hold/reset stick origin,
  and exercise absent/identical inputs, hotplug policy, per-port Pak reads
  and writes, and rumble. Verify the poll boundary and operations without
  relying on the adapter's own mapping for expected values.
- For physical correction and logical player/port settings, use distinguishable
  source characteristics and different logical choices. Observe center,
  near-dead-zone motion, cardinals, diagonals and recenter through supported
  move, swap and reconnect operations. Confirm correction stays with the
  identified source, logical choices retain their scope, and Pak ownership
  stays independent. Include ambiguous identity without guessing calibration.
  Preserve existing per-port tuning through upgrade and scoped reset; verify
  recorded guest samples replay unchanged after host settings change.
- For libretro, record the frontend/build, effective analog settings, callback
  values and guest-observed results. Compare neutral frontend conditioning with
  an explicit nonzero frontend dead zone using the qualified route with no
  additional core dead zone. Check that intended drift suppression occurs once
  while N64 range/gate conversion still applies. Use independent expected
  samples around the threshold and at full cardinal/diagonal travel. A callback
  shim establishes adapter behavior; the ordinary frontend claim needs actual
  frontend evidence under the existing host/device scope.
- Run independent processes with identical content, initial state and
  confirmed inputs. Compare ordered outputs, hashes and first divergent
  subsystem over pre/post-restore observations. Run the reference and actual
  optimized paths on the same guest workload, then qualify distinct OSes,
  x86-64/ARM64 and GPU drivers where supported. Include both same-host and
  mixed-host comparisons. Inject a single controlled input or state difference
  to verify the first-divergence report and bounded, safe stop/resync.
- Exercise delayed/changed predictions, repeated corrections, stalls at the
  prediction cap, replay across resets and disconnection/reassignment, and
  obsolete GPU work after restoration. Compare with a confirmed-only run.
  Use the RDP fixtures for command-buffer/FULL_SYNC ordering, native color,
  hidden coverage/depth, TMEM and feedback history; verify the fields and
  guest status after restoration, with imported and mirrored modes.
- Simulate deterministic network profiles with recorded seeds: baseline,
  asymmetric latency, burst jitter/loss, duplicates, reordering, rate-limited
  link, interruption and reconnect. Reject mismatched media/build/schema/
  hardware/Pak identity, stale epochs and invalid input ownership. Check
  memory, CPU and time ceilings for ordinary malformed/oversize input and
  incomplete snapshots. In real sessions cover LAN discovery and manual
  join, different NAT/address configurations and any supported relay route.
- Compare guest and on-disk save bytes after rollback, manual operations,
  simulated crash and interrupted persistence. Start with different private
  copies on each endpoint and verify owners can retain originals/backups.
  Verify committed effects exactly once and observe audio correction,
  rumble shutoff, reset, and achievement policy at the host API boundary.
  Stock frontend sessions exercise actual negotiation, save rules, hardware
  context/lifecycle in separate processes. Exercise different content and
  core versions, refused loads, and intentional divergence. Observe actual
  admission, simulation, save publication and disconnect after each failure;
  a frontend warning alone does not establish rejection. Seed unused
  chip/Pak regions with synthetic sentinels and verify online host-to-client
  transfer excludes them in the sanitized workflow. Compare both peers'
  original files to prove persistence isolation separately. Qualify
  controller identity on physical devices and close the loop from actual
  buttons to observed output.

### Representative gameplay cohorts

Use legally obtained local content and verify the exact regional revision
and game mode. These are selection workloads for M5-01/02/03/04 and the
online workstream. Open an issue for a distinct actionable mechanism when
needed.

| Workload | What to exercise |
| --- | --- |
| Mario Kart 64 and Diddy Kong Racing | Two, three and four-player splits where offered. Stick range and reaction time, simultaneous inputs, reconnect, race finish/results, and Diddy Kong Racing's mode-specific progression or Pak behavior where applicable. |
| Super Smash Bros. | Four independent players, analog and digital contention, delay versus rollback corrections, interruption and a complete match. |
| GoldenEye 007 and Perfect Dark | Four-player split-screen, separate PAL/NTSC timing, sustained rendering/AI pressure and slow-host recovery. Exercise game-supported two-controller control schemes, and Perfect Dark's modes with their required expansion memory and local player limits. |
| Mario Party series | Long sessions, distinct per-player hotplug, controller permutations and both timed minigames and turn ordering. Exercise Save/Continue where supported by the tested title and mode. |
| Pokémon Stadium and Stadium 2 | Four-player minigames and controller assignment. Treat Transfer Pak-dependent modes separately. Validate the cartridge, Pak and handheld save boundaries only on paths that support the device. |
| F-Zero X | Fast analog response, four-player split and 1× guest timing at native resolution. Treat the disk expansion as a separate hardware workload. |
| Gauntlet Legends | Cooperative progression and long sessions. Verify named Pak ownership, restart and retention using the save mechanism for the tested mode. |
| Authored diagnostics and one additional distinct case | Redistributable port/input, save, timing and GPU feedback probes. Add a peripheral or unusual port topology only where it adds evidence that the existing cases lack. |

### Cost and release evidence

Measure p50/p95/p99 input-to-output latency and emulation step/restore/catch-up
cost, throughput and peak memory, deadline misses, audio underruns and
corrections, checkpoint size/history, rollback/stall frequencies and depth,
time to join/recover, bandwidth and relay egress. Keep guest fields, game
updates and presented frames distinct. Use recorded network traces and
identical modes to compare delay with rollback. For releases with Auto
quality, compare it with fixed native under the same conditions. Define
budgets from the tested support floor and workload before promising a rollback
window or player count across hosts. Include multi-hour gameplay stability for
long-running claims, with counters for drift, retained history and growth.

Keep fast, focused authored regressions and seeded network simulations in
ordinary CI only as applicable to changed behavior. Run real frontend,
physical-device, private title, long-duration, and native backend cohorts
through existing qualification evidence and host scope. Release notes state
actual host, mode, controller and persistence support. A missing test or
fallback-only run leaves that claim pending.

## Performance and automatic quality

### Development targets and release qualification

D23 targets sustained intended **1× guest speed at qualified native resolution**
on representative workloads within the declared PC scope. The owner's reported
development PC has a Ryzen 7 5700X, 32 GB RAM, and Radeon RX 9070 XT with 16 GB
graphics memory. Record actual OS/driver/runtime settings per run. These are
development resources, not published minimum specifications or measured results.

| Host or candidate | Development role | Qualification boundary |
| --- | --- | --- |
| Owner's PC | Current hardware-specific gameplay, graphics, input/audio and performance reference; also a development host | Routine work may use applicable local/cloud evidence without PC access; qualify this PC's actual OS/backend configurations for claims about it. |
| Windows 10 PC with a GeForce GT 1030 | Optional NVIDIA and lower-end desktop tests | Identify the CPU, driver and card memory type (DDR4 or GDDR5) before interpreting results. |
| ThinkPad T480 | Optional laptop and integrated graphics tests | Confirm the installed CPU, active GPU and driver. |
| Owned Steam Deck | Optional future handheld/Linux comparison | No mandatory run, benchmark floor, milestone dependency, or release gate. |
| Owner-reported Xiaomi "9T/K20 Pro" | Available for optional Android testing | Exact model/variant and installed environment remain to be confirmed; no native, renderer, or performance qualification is claimed. |
| Owned Xiaomi Redmi Note 7 | Available for optional Android testing | Installed environment and capabilities remain unverified; no required run, minimum performance, or supported-device claim. |
| H700/RK3566 and other unowned ARM64/Android devices | Possible future portability and efficiency targets | No availability, native verification, minimum performance, or supported-device claim is assumed. |

The phone inventory records availability reported on December 7, 2026, not
verified specifications. Before interpreting a device result, record its exact
model/variant, installed Android/API and firmware, ABI, page size, and relevant
GPU/driver capabilities. Availability does not make either phone a mandatory
reference device or a representative of every Android version or handheld.

Keep caches, background work, and diagnostics bounded; measure CPU/RSP/GPU costs,
cold/first-use stalls, memory and relevant constrained configurations on the PC.
These checks help expose unnecessary cost without predicting handheld FPS.
Other-device qualification is future work when that support claim is pursued.
M0 retains diagnostic-subset acceptance; M3-07 measures runnable integrated
workloads, and paced/sustained PC qualification follows M4/M5.

For sustained qualification, include warmed-up native-resolution behavior and the
relevant cold/first-use costs, separating optional enhancement settings. Report
unmet targets, their likely cause and evidence limits; do not hide them by changing
guest timing, accuracy, the workload claim, or the declared floor. Any proposed
change to the accepted promise follows the [tradeoff workflow](DEVELOPMENT.md#resolving-tradeoffs).

### Measurement and control evidence

Set numerical audio/cache/latency/quality budgets and support requirements from
measured baselines and the proposed support envelope, then qualify the declared
floor. Do not invent universal buffer sizes, cache caps, safe batch limits, or
resolution ceilings before the relevant implementation evidence. Record the
candidate, content/diagnostic identity, settings, backend, hardware/driver/runtime,
measurement method, and relevant cold/warm state. Separate execution, compilation,
loading, host waiting, and instrumentation costs. Report frame-time tails,
deadlines, audio health, latency, memory, and transition costs where relevant;
average FPS alone is insufficient.

Measure headless guest throughput with the benchmark cartridges and
comparison runner in [tools/bench](../tools/bench/README.md). A change meant
only for speed must print the same output as its base on every image.

Distinguish intended guest speed, VI cadence, available game-frame observations,
and presentation rate. Naturally slower games must not be forced to produce a
different guest frame rate to satisfy a host target.

For [resident CPU runs](../crates/pinch64-core/src/reference/resident/tests.rs),
check the bytes left dirty by each width, paired and full COP1 registers,
skipped waits and clocks still owed at a cut. Change ASID, address mode,
physical page, cacheability and permissions after a mapped load. Check
that a refused store leaves the line and exception delivery to ordinary
stepping. Compare against stepped integer IR at a timer match, the last
clock of an RSP lead, an invalidated instruction, and a fault in a branch
slot. Check that the run actually covered the prefix and stopped before
an unavailable access. The fixed-seed mixed test repeats short requests
near both ends of the guest clock range.

For [taken branches](../crates/pinch64-core/src/reference/resident/tests/backedges.rs),
check that a register loop crosses both taken slots in one reference run.
Compare each budget and event cut with integer IR. A load in the slot
can still owe its consumer a clock on the next lap. Require a return to
dispatch for an idle hint, a possible reference store loop or a native
backedge. Check the store itself with `cached_store_loop` as described above.

For a [native block miss](../crates/pinch64-core/src/reference/resident/tests/blocks.rs),
require one lookup after a forward slot and another after a dependent
multiply wait. Both misses can stay in one resident run. Keep the full
debt pending at a refused entry or a cut inside the wait. Compare each
event, interrupt and restored continuation with integer IR. In the
[block cache](../crates/pinch64-core/src/reference/native/block.rs),
check the first discovery and generated retirement, including a multiply
in the slot. Skipping or doubling a visit must fail the test. Check paused
entries, compilation stop, aliases and capacity denials separately.

For [cached LWL and LWR](../crates/pinch64-core/src/reference/resident/tests/merge.rs),
check each byte offset against dirty data with a distinct upper register
half. Only a load replacing bit 31 sign-extends the word. Stop between
loads, change the second line or its translation and resume. Check the
first result, the interlock and any fault at the original byte address.
Require direct resident progress on hits and no progress on refusal.

For a resident KSEG1 store, check all four widths, hidden bits, the
distinct cached alias and the exact remaining store-buffer service
after the fifth store. Cut inside the wait and resume from the
checkpoint. A slot storing over the taken target must leave old bytes
in the instruction cache. A [deferred draw](../crates/pinch64-core/src/reference/native_tests.rs)
must publish before an overlapping store retries. Compare with stepped
integer IR. Use the [posted and palette workloads](../tools/bench/README.md)
for consecutive stores and a single store in a branch slot.

For compiler and native experiments, measure three useful comparisons: controlled
variants that account for common optimizations, the fastest qualified complete
baseline, and the resulting player workload. In particular, account for the
current [reference-only idle-loop shortcut](../crates/pinch64-core/src/reference.rs)
when comparing reference and IR. It covers cached self-branches and a `J`
to its own address, each with a NOP slot or with an ADDIU or DADDIU slot
that adds to its own register, and the
cached kernel Count wait `MFC0 Count; SUBU; SLTU; BNE; NOP` when whole
taken iterations preserve the register state before the next deadline.
Compare the cartridge wait against stepped IR at both ends of the
MFC0-to-SUBU interlock, across Count wrap and at an enabled Compare
interrupt. Each iteration retires five instructions and advances Random
five times in six cartridge clocks or five direct diagnostic clocks.
For a self-branch with a cached flag load in its slot, compare the
[three clock phases](../crates/pinch64-core/src/reference/active_idle_tests.rs)
with stepped execution. Check a changed flag, the annulled slot, a watched
load, Compare, a failed RSP tick, a pending draw and resumption from each
phase. The `rsp-flag` [benchmark guest](../tools/bench/README.md) also
checks wakeups while the RSP runs.
The [RSP lead tests](../crates/pinch64-core/src/reference/rsp_lead_tests.rs)
compare repeated register access against lockstep execution. Poll SP_STATUS
and its mirrors across a signal write, DMA start and BREAK. Verify that
reads keep the local lead, a CPU halt can cancel a projected store, and
the [rsp-status guest](../tools/bench/README.md) sees the final DMEM count
and the two BREAK flags. Check that a CPU read can still claim the
semaphore before a projected test and set. A CPU DMA start must see
only addresses programmed by that tick.
Keep DMA starts, status writes, DPC traffic, malformed moves and BREAK
outside the local prefix.
The [current poll tests](../crates/pinch64-core/src/rsp/current_poll_tests.rs)
run DPC_CURRENT poll loops through local windows of several sizes against
the RSP clocked one tick at a time, while CURRENT steps, jumps and holds.
Give each local window only the intakes that can begin by its last tick
and the ticked control the full schedule. Check a read on the last tick
of a lead and a shorter replay after earlier intakes have retired.
Compare the state at every window boundary and the issued words. Cover
both poll shapes, either compare order, a read in a delay slot before
an ordinary one and reads only in slots, a CURRENT that shows the same
address again after a change point, and load-use waits before the first
lap, including one for the LW's base that only the pipeline comparison
catches. Check that loops that leave every lap, through the compare or
the loaded word, skip nothing even when the registers after each read repeat.
For PI and SI busy polls, compare against stepped integer IR across
DMA completion in an uncached load stall. Check the sampled register,
remaining stall, interrupt EPC and the first subsequent status read.
For a full AI FIFO, sample across the last frame of the first buffer
and check when the branch first sees space. Repeat with a local RSP
and place BREAK during an outstanding load. Compare state before and
after its tick, including the remaining stall. The `tone` and `rsp`
[benchmark guests](../tools/bench/README.md) exercise sustained waits
without and with local RSP work.
The shortcut can also advance a prefix of cached KSEG0 NOPs at a loop head. Check
the exact PC at stops inside the prefix and keep the next device access
and branch in ordinary execution. The native engine can use these
shortcuts during reference fallback. Count these retirements as reference work.
With a cached flag wait at the head of an outer loop, end RSP execution
between the wait branch and its load. Both a cold and a previously checked
outer loop must resume the slot and preserve the final load interlock.
A focused direct-stepping case or diagnostic control can isolate the mechanism
when needed; it does not introduce a normal player-facing backend or fidelity mode.

As capabilities become available, separately attribute demand compilation,
compatible persistent reuse, preparation from local observations, metadata-assisted
preparation, larger regions and native substitutions/services. Count code actually
entered, fallback causes, unused compilation and foreground contention. Include
load/validation, guards and reconstruction, memory/disk and cold/warm costs.
Match guest time and interaction milestones; a fixed field count can represent
different amounts of gameplay when VI cadence changes. Trace runs explain behavior
and remain separate from timing runs. Adopt, narrow, defer or reject each optional
mechanism on its measured increment, without requiring unavailable arms to pass.

For the [later Auto controller](IMPLEMENTATION_PLAN.md#adaptive-quality-evidence)
(M6-27), test the shared policy using synthetic traces for sustained
CPU/GPU pressure, transient/recurring stalls, recovery, missing metrics, scene
changes, stale acknowledgments, manual overrides, and threshold noise. Keep host
clocks, I/O, platform mutation, and canonical guest state outside pure decisions.
Verify that queued changes cannot override later user choices or resource
generations.

Each enabled live control needs separate renderer/state/history and transition/
rollback evidence. Preserve native guest memory effects, required readbacks,
event order, and rendering work. Enhanced images at different scales need not be
pixel-identical; native state and retained visual history address different risks.
Unqualified live scaling stays unavailable or launch-only. Fixed-scale/launch-only
success does not qualify a live transition.

When a release enables Auto, compare it with useful fixed configurations
on the selected host classes. Qualify sustained thermal/power behavior for
an Android release and frontend ownership/missing metrics for libretro.
Do not add long thermal tests to every PR or reduce guest accuracy/timing
to reach an arbitrary performance target.

### External performance comparisons

Use matched Pinch64 builds for routine regression checks and optimization
decisions. Reuse [#40](https://github.com/boburning/pinch64/issues/40)
within the scope of the recorded evidence. Collect fresh external timings only when
an engineering or qualification decision needs them. Identify what
different outcomes would change, choose the smallest relevant workload
and stop when the question is answered or the limits are clear. An
architecture change alone does not trigger a rerun. There is no recurring
comparison suite, parity threshold or per-PR external benchmark.

For a speed claim, match guest start and end markers, actual rendering and
audio work, settings and pacing. Pin revisions and separate cold and warm
results. Prefer timing the same interval inside each process. Account for
presentation, readback and observation costs. Alternate runs with unchanged
copies of the same binary as controls. Report mismatches or unresolved
variation and withhold the affected speed claim. Similar task counts cannot
establish equal output or correct console timing. Keep default player
journeys separate.

### Player experience measurement and release budgets

M4-04 establishes the measurement points and yields paced baselines. M5-03
supplies [relevant comparisons](#external-performance-comparisons).
M5-04 records the proposed host/workload budgets and rationale in its
qualification evidence before applying the release gates. Identify host,
build, driver, frontend, content revision, settings, cache state, measurement
tool and repeat variability. Include a cheap normal
case, the highest-risk representative cases, and a sustained run long enough
to observe the behavior under test. Pick the duration from warm-up, drift,
commit or thermal behavior. Record missing observations and scope the claim
accordingly.

Use two Pinch64 comparisons when changing execution defaults.

- **Cost for equivalent work.** Match starting progress, guest-sampled input,
  device modes, renderer, cache state and output. Change one engine at a
  time and test combinations when they interact. Verify actual generated
  work, refusals and fallback. Alternate run order and retain timing without
  tracing. Compare guest seconds per active wall second and CPU time per
  guest second. Report elapsed time saved on the affected interval against
  unchanged repeats. In the 4-vCPU cloud container, solo runs of one binary
  on one Ocarina of Time window, with address-space randomization on, varied
  by up to about ±10% in emulation-thread CPU. Repeats with fixed stack and code addresses still
  varied by about ±3%, and a layout that ran fast once did not stay fast
  ([#10](https://github.com/boburning/pinch64/issues/10#issuecomment-7888321333)).
  Use about seven or more alternating runs per arm there and report an
  interval. Keep overlapping waits separate. Fewer host instructions,
  more native work or a smaller queue alone cannot establish a speedup.
  Controller pressure thresholds cannot certify 1×.
- **Delivered experience.** Let the real player pick up input naturally.
  Count late or missed samples and record the actual audio and presentation
  endpoints. Keep event-to-swap separate from physical button-to-display.
  Report stalls, drift and recovery separately from intentional pauses.
  Controlled input pickup can hide the delay this run must measure.

| Measure | Method and target basis |
| --- | --- |
| Boot and configuration burden | From a clean profile, start the clock at accepted Open/Load and record first usable output and first control response for cold and warm runs. Count required decisions, per-game overrides, restarts and external lookups, with reasons. The declared default cohort requires zero technical per-title changes. Compare clean installations on their normal entry paths. |
| Emulated speed and native timing | Compare guest time advanced per wall time at 1× and check interrupt/DMA order, VI cadence, audio sample timing and gameplay markers against independent expectations. Preserve console slowdown and irregular native output. Track guest fields, distinct game frames when observable, and host-presented frames separately. |
| Frame pacing and stutter | Timestamp delivery/actual presentation when available. Report frame interval distribution, missed deadlines and burst length with CPU/RSP, pipeline compilation, transfers, GPU waits and intentional waiting separated. Exercise fullscreen/windowed or relevant fixed/variable refresh modes when claimed, including a game with irregular cadence. Use intended presentation cadence and matched baselines to choose tolerances. |
| Audio continuity and A/V sync | Measure guest PCM and AI progress before resampling. During normal paced output record host underruns, gaps, queue occupancy, resampler behavior and A/V marker offset over time. No accumulating drift at steady pace. Check bounded buffering and recovery after a representative host stall or audio-device change. Record phase resets and paused/speculative intervals separately. |
| End-to-end input latency | Measure from a physical button or controlled event to visible output with a timestamped capture or suitable instrument. Use traces to attribute poll, guest observation, queue and display delay. Report distribution, controller transport, display mode and whether the measurement excluded physical stages. Choose the budget from console/game latency, relevant existing comparisons and the measured stability margin. |
| Sustained resource use | Record CPU/RSP cost, GPU utilization/waits, peak and steady memory, allocation/bandwidth pressure, code/pipeline cache growth and first-use cost. Compare relevant optimized backends under identical workloads with a fixed native 1× baseline. The [first PC beta](DECISIONS.md#d32-delivery-boundaries) uses that setting unless the player chooses the optional 2× launch scale. When a release enables Auto, compare it with fixed native under the same workloads. Exercise a representative host slowdown and recovery. On later qualified ARM64/Android devices, add native execution, sustained clocks, thermals and power. |
| Saves and restore | Interrupt a commit at applicable boundaries, including replacement and reopen. Verify the previously committed progress or the complete new commit as defined by the policy, with usable recovery and a single writer. Replay from a selected checkpoint and compare continuation including pending transfers, render and audio. Try invalid states and failed imports while a session and durable saves are present. |
| Diagnostics and usability | Ask a fresh evaluator to complete the clean workflow and identify a next step from a representative unreadable image, unsupported host capability or unwritable save location. Record completed steps, interventions and confused or blocked decisions. Verify that copied diagnostics identify build/path category, backend and relevant state without including private paths or game/save bytes by default. |

Measure capture overhead. Use an independently timed A/V marker or comparable
hardware run where available. A guest trace alone qualifies guest timing. An
adapter timestamp qualifies only the measured part of the physical path. Where
a baseline is unavailable, first gather a reproducible scoped baseline and
document the missing oracle. Keep the corresponding performance or support
claim pending. For numerical budgets use test repeat variability, hardware
cadence and user-visible consequences. Resolve or narrow an unmet release
claim through the existing tradeoff workflow. Keep the budget separate from
the measured result and from any optional feature comparison.

### Persistence stall evaluation

M4-03/#36 and M4-04/#11 reuse these observations on the actual paced adapter,
including the standalone [Slint player](../crates/pinch64-slint/README.md).
Preserve recorded Qt measurements as baseline evidence. Separate ordinary
cartridge/Pak publication from full snapshots. Attribute coherent capture and renderer
materialization, encoding or compression where present, and write/flush/rename
time. A responsive UI does not establish uninterrupted guest/audio production on
its session worker; an SDL result does not qualify a different standalone adapter.

Evaluate off-thread encoding or storage only when measured blocking cost warrants
the coordination. Keep capture at its qualified guest/renderer boundary and pass
owned immutable data through a bounded queue. Preserve one persistence owner,
request ordering, truthful durable completion and recovery. Compare paced
queue/audio health and stalls before and after, including controlled slow storage,
failure/retry, close, save-load-save, bounded backlog/memory and obsolete work
after a session or timeline replacement. Older work must not overwrite the
intended later commit.

Retaining the current path when no worthwhile bottleneck appears is a valid
result. Keep libretro's synchronous serialization and frontend-owned persistence
obligations; this evaluation does not introduce a competing writer, a new beta
dependency or an upstream emulator's numerical latency target.

## Frontend integration qualification

Start with the [player guide](../crates/pinch64-slint/README.md) and
[service checks](../crates/pinch64-player/README.md#verification).
Package checks use the [delivery tools](../tools/package/README.md).
For the original Slint cutover see the
[W4 test plan](SLINT_MIGRATION.md#5-work-packages-and-execution-order),
[A01–A20](SLINT_MIGRATION.md#6-final-acceptance-matrix) and
[completion evidence](https://github.com/boburning/pinch64/issues/370#issuecomment-7881362762).
Keep the applicable checks. A03 describes the engine default at cutover.
For current builds, compare the [desktop report](../crates/pinch64-player/README.md#reading-a-desktop-report)
with [D34](DECISIONS.md#d34-delivery-boundaries) for the host and session
under test.

The following evidence covers the earlier Qt frontend. Preserve the
assertions and reproduce results at the measured revision. The early runs
used Qt 6.8.3. The [pre-cutover instructions](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/frontend/qt/README.md#build-and-stage)
cover Qt 6.12.1. The native workflow used a redistributable cartridge
fixture and real paraLLEl-RDP.

| Evidence | Scope |
| --- | --- |
| [Initial player and deployment (#542)](https://github.com/boburning/pinch64/pull/542) | Windows 11/RX 9070 XT Vulkan and WSL2/llvmpipe workflows exercised guest pixels, keyboard and accessible actions, save failure/retry and disk-sink PCM. Windows launched a CMake stage with the Qt SDK off PATH. The Linux offscreen path retained its scene graph on hide. |
| [Picker, focus and input (#548)](https://github.com/boburning/pinch64/pull/548) | Windows UI Automation and WSLg/XCB/AT-SPI exercised launcher and gameplay actions. Native drag checks covered Copy negotiation and Move-only rejection on Windows and X11. Linux XCB exercised focus loss/recovery, recreation and held-input clearing, closing the earlier synthetic-picker focus gap in the tested configuration. A Linux uinput controller drove the guest and went neutral on unplug. |
| [Frame wake and measurements (#549)](https://github.com/boburning/pinch64/pull/549) | Repeated WSLg/XCB runs exercised focus between actual windows. Windows D3D11 presentation with Vulkan guest rendering and an SDK-free stage preserved expected SRAM. Linux included 150% scaling and actual navigation. Matched WSL2 software/offscreen runs measured earlier GUI delivery; a separate WSLg XCB/OpenGL comparison measured slower Qt input-to-compositor timing (39.45/48.67 ms p50/p95 versus 28.01/35.02 ms for SDL). |
| [Public Qt 6.12 SDK and pause routing (#555)](https://github.com/boburning/pinch64/pull/555) | The reviewed workflow passed on Windows/MSVC with Qt D3D11 and Radeon Vulkan, and on Linux offscreen with llvmpipe Vulkan. Staged Windows also exercised guest output, fullscreen, and Escape pause/resume. See the review and test comments for exact XCB scope. |
| [Move scanout into the handoff (#559)](https://github.com/boburning/pinch64/pull/559) | The Qt 6.12.1 workflow passed on Linux offscreen with llvmpipe. The move eliminates one RGBA CPU copy while retaining GPU readback, the Qt image copy and texture upload. The transfer count comes from source inspection. |

The Qt input evidence covers synthetic and virtual events. Its latency
evidence ends at software presentation or compositor input. For the
[M4-09 / #370](https://github.com/boburning/pinch64/issues/370) journey,
check the Slint player from a clean profile. Record separate evidence for
physical controllers, applicable screen-reader and audio endpoint behavior,
and representative presentation performance. Android, shipped packages/upgrades
and compatibility claims retain their own acceptance.

M4-09 owns the [standalone interaction](FRONTEND.md).
Use the real renderer/session or a representative redistributable
fixture, the intended presentation path and an isolated profile. Record the
candidate, toolkit/features/native inputs, host/backend, configuration,
actual operations and remaining gaps. A fixture result does not claim retail
compatibility, renderer-backed restore or release qualification.

| Boundary | Evidence required for the evaluated slice |
| --- | --- |
| Build and deployment | Reproduce setup and build on the scoped authorized environment. Launch a package outside the development environment with its intended resources/runtime; no user SDK installation. Inspect dependency boundaries so core/headless/libretro and player-service tests do not acquire Slint. Record component licenses, build inputs and platform-specific gaps under M5-05. |
| Graphics and ownership | Show renderer-produced output in the intended game view with a UI overlay. Verify device/queue/image requirements, synchronization, lifetime and resource generations. Exercise resize, fullscreen, hide/return and supported surface recreation. Identify CPU readback/upload or sharing actually used; measure transfers, frame timing, memory and UI contention using the existing player protocol. Do not infer zero-copy or efficient presentation from a visible pixel-buffer demo. |
| Session, input and audio | Exercise Open/Play/Pause/Return and applicable failure/cancellation with explicit operation completion. Verify one application/window/event owner, SDL pumping where retained, keyboard/controller focus across UI/game/modal transitions, input release and healthy output. Reuse M4-02's multiport/device scenarios and M4-04's audio/pacing evidence instead of a second mapper or clock. Protect progress through shutdown and failed transitions. |
| Access and automation | Check keyboard/controller navigation, visible focus, text scaling, role/name/state/action semantics and an applicable real assistive path on the claimed host. Use stable semantic/test identifiers and observable completion; avoid coordinate, fixed-sleep, incidental copy or tab-count assertions. Reuse Rust service tests and D20 agent operations, plus a small set of real UI journeys. Service/headless success alone does not qualify visible interaction or screen-reader behavior. |
| Android preparation and acceptance | Investigate the chosen bridge's Android build, native loading, storage grants and lifecycle/model boundaries early. Record unavailable tools or untested behavior explicitly. Optional AVD/device checks may exercise surface/activity recreation, background/resume, input and accessible navigation; identify their actual scope. M4-05 requires the actual Android path before its product claim. Desktop results, cross-builds or mocks do not establish Android rendering or TalkBack support. |

Apply the [current host scope](#current-host-verification-scope). Early desktop
integration and later player acceptance are separately scoped; missing Android
or other-host evidence does not block independently qualified PC work. Before
expanding the Android UI, resolve the bridge/platform limitations relevant to
that work. Existing diagnostics remain usable while a replacement is qualified.

Use [player measurements](#player-experience-measurement-and-release-budgets)
and a matched existing host path where applicable; do not invent universal FPS,
latency, memory or package-size thresholds from toolkit marketing. Classify
missing capabilities as unverified rather than a passing fallback. Record
actual acceptance and outstanding checks under [D13](FRONTEND.md#decision-checkpoint);
the toolkit migration decision is already approved.

Keep most policy/state verification in Rust and UI checks focused on actual
interaction risk. Most Slint semantic tests use fixed metrics without rendering.
The contrast tests take headless software snapshots, check focus and
press feedback and sample text and background pixels.
The pseudolocale test renders the default and compact layouts in software.
It checks action bounds and reading order, long labels, doubled text size,
ZIP picker layout, untranslated data and both forms of the controller
activity message. The [archive tests](../crates/pinch64-slint/src/surface_tests/archive_tests.rs)
exercise navigation, explicit selection and activation. Use a desktop
journey to check that Cancel returns to Home and a fresh selection opens
the intended member. Verify the resulting guest output and save bytes.

For a desktop check, start the player with `PINCH64_PSEUDO_LOCALE=long`
or `PINCH64_PSEUDO_LOCALE=rtl`. The first setting accents words and adds
about 40% to their length, marking translations with `⟦` and `⟧`. The second
also exercises right-to-left layout and word order. Check Home, play, Pause,
Gamepads, Paks, Game progress and Keyboard at both sizes. Keep game titles,
file names, controller lists supplied as data and filter patterns intact.
Native choosers follow the system language. Unset the variable for ordinary
play and repeat the walk at twice the desktop text size.

The development MCP route can also supply software screenshots. Keep these
checks separate from native presentation, input, dialog and device evidence. Run
affected integration checks when their contracts or dependencies change, and
release checks for the declared artifact scope. This plan adds no broad CI
matrix, paid testing service, screenshot-golden suite or new per-PR report.

### Inspect the Slint player

For before and after views of Home, first folder setup and Game progress, use the existing
software tests with a fresh private directory on each revision that supports
capture. By default the tests write no images. On Linux, run from the root
with a disposable Cargo target.

```sh
shots=$(mktemp -d) &&
SLINT_EMIT_DEBUG_INFO=1 PINCH64_UI_CAPTURE_DIR="$shots" \
  cargo test --locked -p pinch64-slint --features player --bin pinch64 -- --exact \
  contrast_tests::secondary_actions_show_hover_focus_and_held_input \
  surface_tests::visibility_tests::home_pairs_fit_in_reading_order_and_the_first_folder_fits_large_text \
  surface_tests::visibility_tests::a_dated_slot_and_result_keep_the_focused_action_in_sight
```

Check that all three tests ran. Inspect the nine PNGs in `$shots` for hierarchy,
wrapping, focus and held feedback. Match the host, fonts, viewport and theme
when comparing renders. Use the assertions for regressions and inspect the
affected journey in the native player for real input and presentation.

For keyboard edits, use the same capture command with just
`surface_tests::visibility_tests::a_key_conflict_stays_visible_with_its_mapping`
and
`surface_tests::pseudolocale_tests::compact_keyboard_has_full_translated_actions_and_visible_focus`.
Check the result, the focused key and both footer actions together. On a
fresh profile assign F2 to Fast-forward twice. Each attempt should identify
Quick save and leave Tab in place. Listen as you tab through unrelated
mappings. Verify a successful swap separately.

For Game setup, run the capture command with just
`surface_tests::pseudolocale_tests::setup_marks_the_configured_choice_even_when_focus_moves`,
`surface_tests::pseudolocale_tests::setup_announces_a_saved_choice_on_done_without_repeating_it_on_other_ports`,
`surface_tests::pseudolocale_tests::compact_setup_returns_to_the_visible_port_after_back`
and
`surface_tests::pseudolocale_tests::compact_setup_shows_the_chosen_pak_in_both_directions`.
Compare the checkmark with the focus ring. In the player, choose 4 MB
and reopen Console memory. A reader should announce the selection on
Back without first reading Auto. Move to another option and cancel.
While paused, compare Use profile with an explicit choice that gives
the same result. Verify the active setup and the next launch separately.
After a successful save, tab from Done through the other ports. Listen
for one receipt on Done. Check a card conflict separately and keep its warning.
With double text at 420 × 400, leave the fourth port by Escape or controller
Back. Keep the invoking row fully in view and reopen it on the first press.

For Pause, capture
`surface_tests::visibility_tests::pause_shows_gamepads_with_the_reconnect_hint`
and
`surface_tests::visibility_tests::the_page_shows_the_picture_of_the_current_state`.
Check the first page, the reconnect instruction with Gamepads and the
question beside the preview. Try disconnecting and reconnecting a controller
with Pause on disconnect set. Check that you still have to resume. In the
native player, follow an exposed part of the picture through Pause, Game
setup, Gamepads and Resume. Check a screenshot and state preview separately
for the original colors.

Check movement before waiting for the list to settle. At 420 × 400 with
double text, use Shift+Tab from Resume to reach Diagnostics. Tab back to
Resume and press Enter promptly. Try the same with the D-pad and confirm.
Each new action should be fully visible and work on the first press.
Then hide the focused Diagnostics button with the wheel and switch away
and back. The first Enter should only reveal it. The next opens the report.
Run the capture command with
`surface_tests::visibility_tests::a_new_pause_action_takes_one_press_before_the_next_scroll_frame`.
It records the first frame after wrapping to Resume and checks both
motion preferences without a timing threshold.

For Game progress, compare the slot date, result and focused action after
saving and after Cancel. Scroll the warning to the end before dismissing it.
On the native player, listen for a single warning on each visit and the
correct result on return. Check identical hotkey results in succession.
An accessible description can be present even when a reader skips it.

For session warnings, use the capture command with
`surface_tests::visibility_tests::a_large_warning_leaves_both_answers_in_sight`
and
`surface_tests::visibility_tests::a_long_translation_keeps_the_card_question_readable`.
Compare the question and the focused button together, including when the
button shows just the verb. At 420 × 400 with enlarged text, read the whole
warning with Up and Down or the D-pad. Check the first and last lines and
the transition between them. Moving through the warning must leave Cancel
or Stay paused selected. Hold the opening press across the delay and resize.
Move to the other answer, check the full warning with a reader and cancel
without changing any saves. Check Replace with and without its preview.

When changing a shared action, check focus separately from invocation.
On a fresh Home, ask AT-SPI (`Component.GrabFocus`) or Windows UI Automation
(`SetFocus`) to focus Game setup. Read back the focused node and inspect
the ring. A successful call alone can leave focus on Open game. Hold Enter,
move focus to Games folder through the same API and release Enter. Neither
panel should open. Invoke Games folder once via the accessible action.
Check focus on Choose folder, then on Games folder after Done. Exercise
keyboard traversal separately and record actual speech when testing a reader.

Use the [player build prerequisites](../tools/package/README.md#build-the-desktop-player)
and run from the repository root. These are separate development builds.
Keep both features and their environment variables out of ordinary builds
and packages. Use a fresh profile, authorized inputs and a private place
for captures. The examples use a Linux shell.

**Headless inspection.** Choose a free local port. Leave `SLINT_MCP_HOST`
unset for loopback. Set `SLINT_EMIT_DEBUG_INFO` during compilation so Slint
includes element metadata. The executable requires the `player` feature.

```sh
profile=$(mktemp -d) &&
SLINT_EMIT_DEBUG_INFO=1 SLINT_MCP_PORT=46686 SLINT_BACKEND=headless-software \
  cargo run --locked -p pinch64-slint --features player,slint/mcp \
  --bin pinch64 -- --profile "$profile"
```

Connect an MCP client to `http://127.0.0.1:46686/mcp` using the chosen port.
After initialization, inspect `tools/list` and check a real operation.

1. Call `list_windows`, then `get_window_properties` with the current
   `windowHandle`. Pass its `rootElementHandle` as `elementHandle` to
   `get_element_tree`. Check for truncation. Call `take_screenshot` with
   the window handle for a fresh PNG.
2. Use `click_element` on the unique visible, enabled **Game setup…**
   button. Query again for **Pause on disconnect · Off** and click it.
   Wait for **On**, choose **Done**, then reopen setup and verify **On**
   in the tree and a new screenshot. This exercises the session setting.
   Resolve current handles and localized names after transitions.
3. Return to Home. Use `dispatch_key_event` on the window to press
   Control (`eventType` of `Press`, text `\u0011`), then send `q`
   (`PressAndRelease`). Check for a clean process exit and a closed port.

This uses the real player callbacks without a native window. Verify desktop
input, pickers, presentation and devices on their respective native paths.

**In-application live preview.** Use a desktop display and set
`SLINT_LIVE_PREVIEW` at build time. Run without MCP.

```sh
profile=$(mktemp -d) &&
SLINT_LIVE_PREVIEW=1 SLINT_BACKEND=winit-software \
  cargo run --locked -p pinch64-slint --features player,slint/live-preview \
  --bin pinch64 -- --profile "$profile"
```

Open **Game setup…**, change **Pause on disconnect**, then temporarily
edit the **Done** caption in
[setup-panel.slint](../crates/pinch64-slint/ui/setup-panel.slint). Check
that the new caption appears in the same process. The Rust setting and
model survived this edit on X11. Toggle again and reopen the panel to
check the callback. Restore the source and close the player. Rebuild and
restart for Rust changes or changes to exposed properties, callbacks or
model types. Recheck focus and scroll position after reload. With Slint
1.19.1, combining preview and MCP left the old caption in the element
tree even after the pixels changed.

### Authored player probe

The [player probe](../crates/pinch64-desktop/examples/player-probe.rs)
uses the [desktop cartridge helpers](../crates/pinch64-desktop/tests/support/mod.rs)
and the [libdragon compatibility IPL3](../crates/pinch64-core/tests/fixtures/README.md).
From the repository root on Linux, generate the four images in a fresh
directory.

```sh
scratch="$(mktemp -d)" &&
rustc --edition=2024 crates/pinch64-desktop/examples/player-probe.rs -o "$scratch/player-probe" &&
"$scratch/player-probe" "$scratch/games"
```

The generator refuses an existing destination. Keep the images outside
the repository. Start the player with a new `--profile` under the scratch
directory. Use only disposable cards. The interactive images write SRAM
on boot. With a Controller Pak on port 1, boot and each fresh Z press
increment the first byte of its last block at `0x7fe0` and zero the other
31 bytes. Check the card mounted on that port, which may be a different
numbered card. The guest also sends a repeated stereo signal. Set
`SDL_AUDIO_DRIVER=dummy` for visual or storage checks and record the
actual audio route separately.

| Image | Independent observation |
| --- | --- |
| `fill-input.z64` | With 8 MiB, expect a blue center. Hold N64 A for green and release for red. The first new save has four zero bytes followed by 32,764 bytes of `ff`. Each fresh B press and each cold boot increments the first big-endian word. Z advances the card counter separately. |
| `alternate.z64` | Header byte `0x3f` changes from `0x30` to `0x31`. This enables the Joybus clock and can create a separate `.rtc` file. In a ZIP with both images, check that selecting this entry uses its own SRAM file. |
| `blank-vi.z64` | No VI fields. Check the missing-picture observation after ten seconds of guest time. |
| `dark-vi.z64` | Real VI fields with a black picture. Check that the player recognizes a picture. |

Pause and inspect the complete save after play, then end and reopen with
the same profile. Check a fresh input after reopening. Keep results for
these authored programs separate from game compatibility claims.

## Graphics portability qualification

Apply these checks to the affected slices of M2-05, M3-04/05/06/07 and the
existing adapter/release packages. Use the
[graphics strategy](GRAPHICS_STRATEGY.md#delivery-and-work-package-owners)
for optional experiments and platform scope.

On a host with driver-specific upload optimizations, also exercise the
standard path. Record the selected path and imported or mirrored memory on
each host. Before adding standalone startup retries, reproduce an unsuitable
first adapter with a usable alternative. Keep any retry bounded to pre-boot
selection and respect explicit choices and frontend-owned Vulkan devices.

For the [Windows rasterizer policy](DEPENDENCIES.md#parallel-rdp-integration),
compare the default with `PARALLEL_RDP_FORCE_SYNC_SHADER=0` on the driver
under test. Confirm the exact board, driver string and build. Keep uploads
fixed across the comparison. On the RX 9070 XT, 26.11.2 enables guarded
host copies by default and 26.12.1 defaults to Vulkan copies.
Use separate empty test homes. Repeat in each home without clearing
driver caches. In the [public 52-request probe](https://github.com/boburning/pinch64/issues/11#issuecomment-7808990874),
check that the cold path ran, the generic pipeline was queued only once and
all guest observations match. Exercise a foreground specialization failure
in a diagnostic build. The generic path must still dispatch the draw.
Also hold the queued worker until after the foreground recovery pipeline
has moved to Granite’s read-only cache. Let another frame promote the cache
again. Check for a single creation and destruction of that pipeline.
Check foreground stalls and total time including shutdown, then replay
mixed draws through later play and compare pacing and audio deficits.

| Boundary | Evidence to retain |
| --- | --- |
| Guest effects | Replay the same framed commands, modeled source bytes/versions, observation point and VI inputs. Check expected native RDRAM ranges, hidden/depth/coverage, TMEM, event/interrupt order, VI format/field history and guard bytes. Use a conservative serial exchange for overlap comparisons and independent authored, hardware or named external-reference evidence for accuracy claims. A new capture format requires a real consumer. |
| Profile and fallback | Record the actual device/driver, enabled and required features, tested optional paths, memory mode and executing frontend. Use controlled capability inputs for device-choice and unsafe-import decisions. For the declared hardware/frontend scope, test available alternate-device and import/mirror paths and frontend-owned refusal. A modeled case establishes decision logic. Compare the first effect or presentation that could differ on the hardware path under claim. Use the existing [Vulkan fixture commands](DEVELOPMENT.md#parallel-rdp-fixtures). Software Vulkan exercises the shader and Vulkan path on CPU. Its evidence shares the production RDP algorithm and applies to the software device. |
| Continuation | Compare uninterrupted and restored execution through the first relevant read, subsequent drawing and VI/audio output. Include existing tile/TMEM/feedback and noise cases, held or incomplete work where claimed, and old-generation writes during retire/recreate. Inject failed rebuild at the SDL F7 caller. Check failure without panic or a timeline-change acknowledgment. Distinguish pre-attempt live, target snapshot and durable bytes, and verify frame retirement and preservation of the pre-attempt session and its confirmed progress across recovery. Cover overlapping renderer creation and retirement on existing reset/cold-boot paths and any proposed staging or device sharing. [Rebuild failure #562](https://github.com/boburning/pinch64/issues/562) · [Instance dispatch #8](https://github.com/boburning/pinch64/issues/8) Cross-renderer or rollback claims require evidence for those exact scopes, including suppression of unconfirmed host effects. |
| Delivery and cost | Record scanout, CPU copying, upload or native sharing, presentation and physical output as applicable. Compare native-equivalent workloads and fixed quality. Use [measurement and control evidence](#measurement-and-control-evidence) for warm and cold costs, sustained cadence/audio/latency and power where relevant. Test actual packaged lifecycle on the claimed frontend. |

## Enhancement qualification

Apply D28's [feature scope and delivery map](ENHANCEMENTS.md) to the actual
standalone or libretro path. Record content/revision, active recipes/assets,
build/backend, host/display, effective settings and declared observations.
Separate native baseline, enhanced output and deliberately changed game behavior.

| Claimed family | Focused acceptance evidence |
| --- | --- |
| Scaling, filters and display geometry | Compare guest-visible memory/events with native operation; inspect enhanced output, active aspect, HUD/text, 2D seams, interlace and relevant history across mode/scale/restore changes. Check supported values, reset and live versus launch-only limits. |
| Packs, presets and capture | Exercise the adopted format, invalid/partial input, cancellation, bounded decoded resources, cache invalidation, disable/removal and original-output fallback. Measure cold/warm/streaming cost; identify raw/composed capture and overhead. |
| Game modifications and cheats | Derive intended effects independently, then verify revision matching, conflicts, application/removal, restart and code-write visibility. Cover game speed/physics/timers/audio where affected, safe progress identity, and refusal of incompatible restore/replay/peer settings. |
| Speed, input and progress conveniences | Check effective speed, hold/toggle/focus loss, return to 1× and audio/deadline recovery without altered guest event ordering. Reuse actual input, persistence and renderer-backed restore evidence; verify confirmed effects under rewind/speculation where claimed. |
| Interpolation, HDR and VRR | Qualify actual scene/history and display/compositor behavior, latency and costs. When program information is consumed, verify object/matrix/camera validity and history reset across changed code, scenes, camera cuts and restore. Preserve native readback/feedback and distinguish presentation interpolation from higher simulation rates. Screenshots, present-mode selection or repeated output alone do not prove smoother game updates, HDR or VRR support. |

Use representative behavior/scene cohorts and meaningful unsupported controls,
then only the combinations a release claims. Exercise applicable frontend
ownership, save/replay/netplay and achievement/service eligibility explicitly;
unverified combinations remain unavailable with a reason. Keep tests at the
smallest useful boundary and reuse existing diagnostics. This adds no exhaustive
matrix, per-game CI job, new mandatory device lab or blanket suite requirement.
Record each optional family's adopt/narrow/defer/reject or delivered outcome and
outstanding work in its issue; an early pilot is not universal compatibility.

### Cheat pilot

`pinch64 cartridge run --cheats FILE` applies a GameShark code file: one
`XXXXXXXX YYYY` code per line with `#` comments. The supported subset is 80/81
cached stores, A0/A1 uncached stores, D0-D3 conditionals, the 50 repeater,
F0/F1 boot-time stores and 88/89/A8/A9 button stores (see `pinch64_host::cheats`). The runner reads the file before boot and refuses
it whole, with a line number, for any malformed or unsupported line: another
code type, text that is not two hex fields, a byte value above `00FF`, an odd
halfword address or repeat step, a conditional or repeater not followed by an
80/81/88/89/A0/A1/A8/A9 store, or an address outside installed RDRAM (8 MiB with
`--expansion-pak`).

Codes are written for one game revision, where another revision can keep
other data at the same address. Before its codes, a file can name the
cartridges it is for: `cartridge NSME 00` names a header game code
(`0x3B`-`0x3E`) and version byte (`0x3F`), and `cartridge sha256 HEX` the
whole image in canonical byte order. A header line also accepts hacks
and other dumps that keep the header; the digest is the strict choice, and
the only one for a game code that is not four ASCII letters or digits.
With any such line, the run refuses
another cartridge, or a 64DD with no cartridge, before the first request,
naming both. The lines are not codes: `--movie-out` does not record them,
and snapshots and movies bind the cartridge already.
`cartridge_lines_name_the_revisions_the_codes_are_for` covers the parser
and the match.

A line `[NAME]` names the codes after it as one cheat, and the runner applies
every named cheat. A RetroArch `.cht` file is read too: the runner applies the
cheats it enables. RetroArch's own memory cheats (`cheatN_handler = 1`) can't
be used. `pinch64_host::cheats::CheatFile` lists the cheats of either file for
a player to choose from, and its tests cover both forms.

Boot-time F0/F1 codes are cached stores made once per boot: at the first
request boundary after a cold boot or reset that finds the VI enabled,
before the other codes, where mupen64plus-core makes them at its first VI.
Boot-time codes set after that wait for the next reset. A game that
enables the VI for a logo before it loads its main code, or a 64DD boot
whose IPL enables it first, overwrites a boot-time patch to code loaded
later, as under mupen64plus-core. Snapshots record whether a
boot's codes have started, so a restore neither repeats nor skips them;
`boot_time_cheats_apply_once_per_boot_when_codes_start` covers this.

Button codes 88/89 (cached) and A8/A9 (uncached) store only before the
requests where the host holds the GameShark button, as the device
reads its own button. Like the other codes, they apply only while the
game has the VI enabled (see below). The button is a host input, which only
the Slint player binds by default: `--gameshark-press REQUEST` holds it before that request, and the
libretro core's `pinch64_gameshark_button` option makes controller 1's
Select the button. A conditional before a button code still decides
whether it stores. Other code types, such as D8, are refused.
`button_cheats_store_only_while_the_host_holds_the_gameshark_button` covers
the session rule.

The other codes apply in file order before every field request, but only while the
game has the VI enabled (`VI_CTRL` selects a pixel type), which can start
while the screen is still black; a game that turns the VI off pauses them.
`cheats_apply_only_while_the_game_has_the_vi_enabled` in the host's
cartridge tests covers the start, the pause and a state restored from boot.
This rule is a deterministic host choice that reads guest state and the
snapshot-recorded start of this boot's codes, so a restored snapshot or a
replay applies codes at the same requests; the
device runs its list from the game's interrupt handling. Applying codes from boot let
boot code and early setup see the writes, and one retail game never
produced a picture. A cached store writes the D-cache line that holds
the address, so a program that keeps a value in a dirty line sees it. Unlike
a CPU store, a cached store with no holding line writes RDRAM instead of
allocating a line; the program's later loads see the same value. An uncached
store writes RDRAM. Like the device's CPU stores, no store invalidates the
I-cache. Unlike them, no store takes guest time. A code patch in RDRAM reaches the program when
it next fills that I-cache line, and code still in the cache runs unchanged until
then, so a patch to code that never leaves the cache may never take effect. A
patch held in a D-cache line waits for that line's writeback. A cached store
that no line holds reaches RDRAM sooner than the device's write-allocating CPU
store would. Native loop regions and blocks check their words when the line
changes, discard code built from the old words and warm up again. The core's
`code_patch` tests patch a KSEG0 hot loop that a region or a block runs. Native,
reference and stepped integer IR keep the old word while the line stays, then
switch to the new one once the program invalidates the line, with matching state
at every request. Guest stores to code and DMA overlays have their own tests.
A conditional reads what the program would load. A store to RDRAM that is not
mapped yet is skipped and counted. The report adds
`Cheats N codes SHA-256 X stores S skipped K` (JSON `cheats`).

The libretro core applies the frontend's cheat entries with the same
parser and rule (see its [README](../crates/pinch64-libretro/README.md#cheats));
`frontend_cheats_reach_the_value_the_game_keeps_in_its_cache` covers entry
order, refusal, removal, state load and reset. A state records the
SHA-256 of the active codes (as for a movie's `cheat` lines) and restores
only into a session with the same cheats, or with none for a state saved
without them; `a_snapshot_restores_only_with_the_cheats_it_was_saved_with`
covers the refusals, which leave the machine unchanged. `--movie-out` records the
codes as `cheat` lines, and `--movie` applies the movie's own codes and so
refuses `--cheats` (see `--movie-out` under
[headless cartridge field runs](#headless-cartridge-field-runs)). A trace
binds no cheats, as it binds no input: `--verify-trace` needs the same
`--cheats` file and `--gameshark-press` requests as the run that wrote it. Code-record files do not record
cheats, so `--cheats` conflicts with `--code-verify`.

The Slint player reads the same file format (`--cheats FILE` or Game setup)
and applies it before every field. Its GameShark button is a
held key and gamepad shortcut (`Player::set_gameshark`), covered by
`the_gameshark_button_acts_while_held_on_every_kind_of_step`. The player
service's `cheats` progress tests cover the separate progress folder, and
`every_step_applies_the_cheats_and_a_restart_keeps_them` the session.
`Player::change_cheats` changes them in a paused game, and a save state
saved with other cheats loads without bringing them back:
`cheats_change_only_while_paused_and_outlast_a_state_saved_without_them`.
With a patch as well, the codes and any `cartridge` line are for the patched
game: `cheats_for_a_patched_game_use_its_own_saves`.

### Exact-base patches

`pinch64 cartridge run --patch FILE` applies a BPS patch to the cartridge
image before boot (`pinch64_host::patch`, written from the public BPS
specification). Repeat `--patch` to apply several in the given order, each
to the exact bytes the previous one produced. A patch's source CRC-32 and
size must match either those bytes as given or their canonical z64 order,
so a patch made for another revision, or for a byte order other than the
given bytes or their z64 order, is refused before boot (startup stage
`input`, as is a patch file that cannot be read); the report's `patches.applied[].source` says which
view matched. The decoder checks the patch's own CRC-32, bounds every
copy, refuses a target larger than the cartridge ROM aperture, and checks
the result against the target CRC-32, and a result that is not a
cartridge image is refused as the patched image. The run reads the image
and patch files and never writes them; an output path that names a patch
is refused like any other input.

The patched image is the run's content: `cartridge_sha256`, and so
movies, traces and snapshots, bind the patched image's canonical SHA-256,
and the report keeps the original's under `patches.original_sha256` with
each patch file's SHA-256. A movie recorded with patches replays only on the
same patched image, whether `--patch` builds it or the file already holds it. Headless runs take saves only from explicit `--save`
files, so patched progress stays apart unless the user passes the same
file. The Slint player opens a patched game with progress of its own
(`a_patched_game_keeps_its_progress_apart_from_the_original` in
`pinch64-player`). The unit tests in `pinch64_host::patch` and
`a_bps_patch_changes_the_image_that_boots_and_its_identity` use authored
images and patches built by the specification, plus one hand-assembled
patch whose checksums came from Python's zlib; no game data is involved.
`a_patch_from_flips_boots_the_game_it_describes` boots a public homebrew ROM
with a patch that Flips, an independent BPS tool, made
([origin](../crates/pinch64-headless/tests/fixtures/libdragon-overlay/README.md#the-flips-patch)).

### Image clarity comparisons

Use the [appearance choices](ENHANCEMENTS.md#resolution-and-appearance) to
frame a concrete question. Can a player read a label or track a distant
object more easily while moving? Compare the raw VI scanout and the actual
composed standalone view separately. The [Slint window](../crates/pinch64-slint/ui/app-window.slint)
requests smooth sampling of the [opaque image](../crates/pinch64-slint/src/video.rs)
at the final aperture. Inspect that view on the named backend. A headless
frame hash alone cannot show the sampling. Keep the
[earlier Qt implementation](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/frontend/qt/player.cpp)
as a historical reference. The table describes comparisons to run when
both paths exist.

| Trial | Internal scale | VI resampling | Final sampling | Question |
| --- | --- | --- | --- | --- |
| A / B | 1× | Game default | Linear / nearest | How much softness comes from resizing the same image? |
| C / D | 1× | Reduced, if supported | Linear / nearest | Does changing VI resampling help at either output setting? |
| E / F | Fixed [2× trial](GRAPHICS_STRATEGY.md#first-higher-resolution-trial) | Game default | Linear / candidate scaler | Compare A with E for scale alone, then E with F for output sampling. |
| G | Same as F | Same change as C | Same as F | Does reducing resampling still help at higher resolution? |

Start with the smallest useful pair. Nearest sampling is a diagnostic.
Keep texture sampling, other VI effects, active aspect, window pixel size
and source content fixed. Reuse the same scanout to compare final samplers.
For renderer changes, replay the same inputs and starting state, match
guest fields and check native effects independently. Record the build,
adapter, host, display size and capture point. Repeat timing runs with
capture disabled.

Choose relevant scenes from [existing routes](compatibility.json). Try
Super Mario 64's first star for edges, Paper Mario's party menu for text
and seams, Doom 64's dark corridor and map for contrast, or the forest in
Ocarina of Time for atmosphere. With the right unlocks, try Star Fox 64 over
the water in Corneria for motion or Yoshi's Story in Magma Castle for sprites.
Check interlacing with a serrated field fixture or a verified
Driving Strikers 64 mode. Collect fresh matched captures. Use authored
fixtures for repeatable public checks and keep private inputs local.

Review short unlabeled clips in varied order alongside stills. Include pans,
mixed HUD and scenery, fades or field changes as relevant. Record readability,
shimmer, uneven pixels, lost details, seams and preference separately from
automated regression results. Check [paced delivery](#performance-and-automatic-quality),
audio, tail latency and memory against fixed settings. If the benefit vanishes
in motion, keep the simpler choice. Reserve games outside tuning for broader
claims. Report the outcome and limits in the owning issue.

## Automatic behavior qualification

Use the normal entry paths and existing [player journey measurements](#player-experience-measurement-and-release-budgets).
Record clean/warm profiles, build and platform, eligible decisions, selected
and effective values, reasons, outcome and user effort. Report
implemented, experimentally demonstrated and qualified behavior individually
for each applicable scope. Measure independent guest observations when a
choice could change guest progression.

| Cohort | Focused evidence and owner |
| --- | --- |
| Clean launch and failed initialization | M3-04/M4-08/M4-09 exercise a known startup, unavailable feature, valid dark or slow first scene, failed renderer/surface and bounded fallback exhaustion. Count successful defaults, retries, time to controlled play and required interventions. Check that failure never becomes a successful capability sample and fallback keeps preferences and committed progress. |
| Configuration and identity | M4-01 supplies verified requirements. M4-08/M4-09 exercise exact revision and unknown content, scope reset, invalid or frontend-owned settings, a lost capability and newer user changes during asynchronous realization. Once a release enables Auto (M6-27), test stale trials across driver/backend, output and resource generations. M5-02 tracks false positives and missed matches by evidence level and preserves prior scoped outcomes. |
| AV and performance | M3-05/M4-04/M4-08/M5-04 qualify fixed native 1× for the first beta ([D32](DECISIONS.md#d32-delivery-boundaries)); once a release enables Auto, M6-27/M5-04 compare it with fixed native. Use matched paced runs with guest time, unique output, queue/deadline tails, host waits, interpreted audio xruns and physical latency when claimed. Include irregular cadence, PAL and NTSC, cold compilation and a sustained slowdown/recovery. Test display/audio route changes and missing timing data. Compare steady-run and recovery windows separately. |
| Durable progress and transaction edges | M4-03 with the relevant adapter injects failures preparing, writing, replacing, reopening and publishing. Include storage full or removed mid-write, external changes, failed switch after image resolution, restore failure after candidate initialization, obsolete callbacks and retained prior recovery. Use independent sentinel data per owner. Check safe cold reload before claiming recovery. |
| Checkpoints and migration | M4-03/M6-18 qualify continuation, age/retention, write amplification, foreground stalls and interrupted publication on the claimed storage. Migration starts with a read-only preview, detects ambiguity and conflicts, covers unequal byte patterns and reloads the result in a clean session. Record successful conversions only by proven source/version/medium. |
| Input and access | M4-02/M4-05/M4-09 exercise ambiguous reconnect and identical controllers, keyboard recovery and claimed built-in/touch/remote transitions. Compare assigned port and guest-observed values while preserving Pak ownership. Test whether a fresh evaluator can identify a reason, reset an override or return to automatic behavior. |
| Optional content and networking | M6 exercises renamed, relocated and duplicate content, conflicting recipe identities, read-only import and offline behavior. Compare session/effective configuration before peer bootstrap, ensure consent covers connection and media disclosure, and test confirmed persistence after recovery where claimed. Libretro uses the applicable frontend evidence in M4-06. |

Use small redistributable fixtures and controlled fault injection for decision
and transaction cases. Compare Joey64 only on relevant Android devices and
scoped workflows, with current comparable builds for release claims. Count
maintenance obligations when comparing alternative drivers, metadata sources
and dependencies. Add sustained or physical tests to the affected qualification
only when the claimed behavior depends on them.

## Fixtures, reports, and completion

Use first-party synthetic or appropriately licensed redistributable diagnostics
and retain provenance. Keep copyrighted games/BIOS, personal saves, credentials,
and private user libraries out of fixtures. Game-derived graphics captures may
contain protected data and remain local unless separately cleared for publication.
Tracing is opt-in, bounded, and explicit about truncation; no automatic telemetry
is needed.

Record actual commands/cases, candidate, results, reproduction details, and limits
in the existing PR/issue or a useful dated evidence record. Separate compilation,
executed backend, adapter, device, gameplay, and release claims. A feature remains
in Verification while explicit acceptance is incomplete. Passing tests do not
establish universal compatibility, and a merge does not establish release readiness.

## Artwork and catalog qualification

Apply these cases to the claimed [M6-19 artwork slice](ARTWORK.md#delivery-sequence-and-ownership),
using authored or cleared images and deterministic provider responses. They
qualify optional artwork delivery, not an additional beta or all-provider gate.

- Match a known release and distinguish another region/revision, ambiguous
  names, renamed paths/display labels and unknown/homebrew content. Exercise
  correction and per-role selection. None may change content/save identity,
  hardware resolution, compatibility claims or the ability to Open directly.
- Exercise offline first use with local art/fallback, successful acquisition
  followed by offline restart, and timeout/quota/stale-reference failures.
  Entries and launch remain usable; cached permitted art survives failure.
  Observe the actual UI's missing/loading/result behavior, not only a service
  response. Bound prefetch and background work against usable navigation/play.
- Refresh and clear evictable caches while explicit local and downloaded
  selections remain intact. Check corrupt/oversized data, cancellation,
  interrupted writes and stale asynchronous completion after a selection change.
  Verify no partial replacement, escaped path or deletion of originals/saves.
- When catalog distribution is introduced, verify reproducible imports and
  reviewable diffs with source/notices. Exercise stale asset repair, invalid or
  incompatible data, interrupted replacement and last-usable-catalog recovery.
  Local corrections/selections and running sessions remain unchanged; packaged
  catalogs need no online freshness check. Independently delivered corrections
  qualify their own origin/integrity and compatibility path.

Record the real provider access, cache/distribution terms, credential handling
and request limits before enabling that integration. A successful mocked request
does not qualify external access or asset rights. Keep live-provider checks out
of ordinary required CI; recheck external conditions at adoption and when the
integration or relevant terms change. No recurring provider matrix or copyrighted
game-art fixture collection is needed.

## Compressed cartridge qualification

M4-01 qualifies shared preparation. M4-09 qualifies the actual Open picker,
drop, positional launch, keyboard selection, cancel and recovery through the
PC player. M5-05 repeats these observations from the distributed package. Use
redistributable fixtures and compare raw, stored ZIP and deflated ZIP across all
three dump orders. Verify normalized bytes, SHA-256, effective hardware, and
existing cartridge and Pak progress. Compare the selected images in ambiguous
archives, including duplicate names, unrelated files and invalid ROM candidates.
Eligibility uses the same cartridge layout and supported IPL3 authentication
as ordinary boot. Only where that finds no game does the player look again, within
the same time budget, for images with
[changed boot code](ARCHITECTURE.md#changed-boot-code). An eligible image still needs normal gameplay qualification.
Check original archives and save bytes after corruption, truncation, unsupported
formats, cancellation and attempted Open during play. Verify retry and an intact
active session wherever the adapter allows opening a new source during play.

On Windows and X11, drop one local file with both Copy and Move available.
Check that the source receives Copy and the player opens that file. Repeat
with Move alone, two different files and the same path twice. Each refusal
must leave Home idle without creating progress and return no accepted action
to the source. Check the final result separately from cursor feedback, even
after returning from fullscreen on Windows. Check the original files after
every drop.

On X11, delay a submitted drop's selection reply. Replace it with a second
drag and complete a valid Copy. The displaced source gets one refusal.
Deliver its stale reply before and after the Copy and check for extra
launches or completions. Leaving before submitting a drop gets no completion.
Repeat the delay while opening another ZIP and canceling its member chooser.
Returning to Home must leave the older drop invalid.

For the ZIP scope, record both declared and actual expanded sizes. The maximum
cartridge is the 252 MiB physical ROM aperture. Discovery can inspect up to two
apertures of candidate output, while the selected decode retains a single image
in memory. The archive envelope adds 8 MiB to two apertures for headers and
incompressible input. Metadata iteration limits the archive to 4,096 members
and retains only bounded display labels and candidate digests. The selected
member is rechecked against the discovery digest. The second look for changed boot
code has its own read and expansion limits. Verify source reads, expansion
and a cooperative 15-second time budget at the production boundary. The timeout
and cancellation checks run between I/O and decode chunks and after canonical
normalization. Record cancellation latency separately from OS stalls and renderer
or device initialization. Measure new-process launch time and peak resident memory
for both ordinary and large, poorly compressible cases. Avoid interpreting cache-
warm runs as cold storage measurements.

Cover exact compressed stream termination, CRC and data descriptor agreement,
and directory range and entry-count validation. The decoder uses the checked
ZIP footer bytes throughout parsing. ZIP64 end records, split volumes and
encrypted entries are outside the supported ZIP envelope.

For 7z, also qualify compressed headers, solid and non-solid layouts, and
preflight limits on aggregate decoder memory and solid prefix work before any
file is mounted. A dictionary limit applied separately to each codec is
insufficient evidence. The reader runs one decoder at a time, with at most
256 MiB of dictionary and never more than its block holds. A header takes at
most 2 MiB as stored and again as decoded. All decoded data counts against the
two apertures, also what is skipped. A game needs a matching checksum, and its
whole block must end exactly where the header says. Fixtures come from 7-Zip
itself, and damaged headers are resealed so that their checksums are right. Repeat comparable cold launch and cancellation
measurements. Android document providers and real libretro frontends qualify delivery
and progress ownership in their existing M4-05/M4-06 scopes.

## X11 connections

Use a private Xvfb server for the two ignored Slint tests. One owns the drop
selection and the other blanks and wakes the screen. Set `PINCH64_TEST_XVFB=1`
only for the test process on that private display. On Ubuntu 24.04 run the
[Linux player checks](../.github/workflows/player.yml) with `-nolisten unix`
to leave only the abstract socket. Repeat without that option to allow a
filesystem socket. Keep TCP disabled and unset `WAYLAND_DISPLAY` and
`WAYLAND_SOCKET` for both. When changing runner images, check which sockets
the system libxcb supports.

In the running player, check the [drop replies](#compressed-cartridge-qualification)
on each display that opens Home. With the X saver set to a short timeout,
verify that it activates at idle, stays off during play and activates again on
pause. A window and guest pixels alone cannot prove either extra connection
works. Xvfb cannot establish physical monitor wake or controller behavior.

## Product boundary qualification

Apply these checks to the affected path in the existing package. Use authored
or cleared fixtures and retain only the evidence needed to reproduce or verify
the result. Optional features add checks when claimed.

| Boundary | Evidence |
| --- | --- |
| Local content and write authority | Use the normal launch path for a known image, a same-image alternate byte order and an unsupported/truncated input. Verify bounded reads before allocation and that failed input retains the running session where supported. An archive or patch adds corrupt entries, cumulative expansion/work limits, cancellation and exact source/result checks. Test that read-only input and optional/unavailable library metadata cannot change saves or block a valid direct open. |
| Optional library artwork | Apply the [artwork cases](#artwork-and-catalog-qualification) when that slice is claimed. Qualify identity/region selection, offline availability, failure/cancellation, protected user art and catalog updates without giving metadata authority over play or progress. |
| Ordinary saves and recovery | Test asymmetric authored values for each claimed medium and foreign profile, so byte reversal, padding, Pak slot and truncation are observable. Exercise a successful cold reload, rejection, external replacement/concurrent writer protection, disk-full or interrupted commit and the [ordinary-save recovery journey](#ordinary-save-recovery-journey). Verify source and previous destination retention and exact round-trip only for claimed lossless formats. Qualify frontend-owned storage on a real frontend when applicable. |
| Checkpoints, movies and tools | Start from a declared boot/media set or checkpoint. Cover unfinished modeled work and compare uninterrupted with restored continuation. For a supported movie, vary an input intentionally and report the first divergent observation. Exercise relevant ports and actual input polls separately from VI and displayed frames. Verify idle/unavailable renderer paths honestly, and enforce the playback effect and persistence scope. Decoder-only success does not qualify a foreign movie or hardware playback. |
| Host lifecycle and accessibility | Run normal Open/Play/Pause/Return plus a recoverable failure through the packaged controls. Observe focus/modal navigation with keyboard and a representative controller, including reconnect and ambiguity. Test a real assistive technology for each claimed accessibility path. For claimed display/audio modes, exercise mode/default-device changes and restore with measured pacing and clear status. A support claim requires the actual host and device capability. |
| Diagnostic and compatibility export | Include explicit schema, scope and outcome fields. Preview and save a shareable example without private paths, credentials, raw memory, save bytes or proprietary assets. Check release notes and any offline/static view against the same evidence records. Community reports can nominate or reproduce scenarios. Independently qualified evidence carries its own provenance. |
| Shipped artifacts and launch | Verify exact artifact, target/features, checksums, available provenance and matching symbol/build identity. Distinguish independent rebuild evidence from verifiable build origin. Exercise supported install, update, rollback or recovery and uninstall with representative existing saves. Qualify the published invocation against the normal session, arbitrary working directory and platform path behavior. Test focus and process status for the launcher claims made. |

Use small directed parser and transaction tests for known failure cases.
Property-based or locally fuzzed decoder checks can add confidence when a
surface has significant input variability. Choose bounded harnesses with
meaningful invariants such as no out-of-budget allocation, no partial
publication, and unchanged durable originals on rejection. Preserve useful
minimized regressions with provenance. Use scheduled or hosted runs only
when demonstrated need warrants the cost.

### Full-disk and failed-flush save writer checks

The profile writer (`SaveHistory::write`) is checked against real ENOSPC
on Linux. A tmpfs of 256 KiB is filled first. The writer then runs out of
space while staging the new save, and again after staging while retaining
the outgoing save's recovery copy. Each failure must leave the committed
save and earlier recovery copy unchanged and no `.partial` file behind.
After space is freed, the same history must commit and retain a copy. The
same space limit also blocks a new card (`create_owned_state`). Its final
name and stage must both be absent on failure. Creation must succeed after
space is freed. The test requires an empty tmpfs of at most 256 KiB and
a host with 4 KiB pages. CI mounts the tmpfs with sudo. Locally, with
sudo or as root without it (no features are needed):

```sh
sudo mkdir -p /mnt/p64-small
sudo mount -t tmpfs -o "size=256k,mode=0700,uid=$(id -u),gid=$(id -g)" tmpfs /mnt/p64-small
PINCH64_SMALL_TMPFS=/mnt/p64-small cargo test -p pinch64-host --test full_disk -- --ignored
```

The last write of a room is checked in the same way, on an empty tmpfs of
1 MiB (`size=1m`). A room whose first write to fail is that at the end stays
open, also with the link cut or the other player gone, and the last file stays
as it was. Once there is space, ending it writes only what both machines agree
on. A test without a full disk covers the same steps on every host.

```sh
PINCH64_SMALL_TMPFS=/mnt/p64-room cargo test -p pinch64-player --lib a_full_disk_is_found_as_it_ends -- --ignored
```

For a new file, the host storage tests also refuse hard links and check
that an occupied name survives, including one taken during publication.
On Linux, an inotify watch counts appearances of the final name. A
temporary empty file followed by a rename would pass a final byte check
but fail that observation.

Errors that only fsync reports, as failing or removed media would, are
checked by `crates/pinch64-host/tests/sync_failure.rs` on Linux with glibc.
Each case reruns the test binary under a small `LD_PRELOAD` library,
compiled with the system C compiler (`CC`, one program, default `cc`), that
makes `fsync` fail with EIO for one path. A failed flush of the stage or the
recovery copy, or a failed sync of either directory before the rename, must
return `BeforeReplacement`. The committed save and the earlier recovery copy
must be unchanged, with no `.partial` file, and a recovery copy that became
visible must be complete. A failed directory sync while reusing that copy
must also keep the committed save, and the next publication then commits. A
failed directory sync after the rename must return `DirectorySync`. The
parent process, which did not run the failing publication, then reads the
new save and both recovery copies complete, and publishing the same bytes
again commits. The library fails the call without reaching the kernel, so
the cases check the writer's results and the files it leaves visible, not
what failing media would retain. CI runs it with the workspace tests.
Locally:

```sh
cargo test -p pinch64-host --test sync_failure
```

### Ordinary-save recovery journey

M4-03 owns validation and publication; M4-09 owns the standalone interaction.
Reuse the writer and independent retained-copy/import fixtures for the
cartridge/Pak and storage scope the action claims. Exercise the
[Slint controls](../crates/pinch64-slint/README.md#manage-progress) and
verify [files and completion](../crates/pinch64-player/README.md#writes-copies-and-recovery).
Retain the earlier Qt workflow assertions as a reference.

- Check a clock-only failure and a simultaneous cartridge save failure.
  Pause must identify the affected files. Only the cartridge failure in
  this pair blocks ending. Check the separate per-file reasons without
  local paths in the report. Repair the cause in a disposable profile
  and verify the retry. Exercise **Copy saves and end…** separately,
  including cancellation, the completed receipt and the unchanged clock.
- Start with distinguishable current and recovery contents for the same game
  or card. Through normal controls, cancel a selection, then recover into an
  occupied destination. Preserve the source and previous destination, keep the
  intended media binding, and verify the chosen guest-visible progress after a
  cold reopen. Setup may prepare files; completing recovery must not require
  the evaluator or test to move or rename profile files.
- Create a conflict between confirmed live progress and externally changed
  stored contents. Exercise the supported explicit choice while retaining both
  versions. Include cancellation and a completed retry or export/end route.
  An unconfirmed replacement or incomplete copy must not be reported as safely
  saved when ending the session.
- Change the destination after selection, and separately make the required
  writer unavailable. Verify stale publication is refused and another writer's
  ownership is preserved, keeping source, competing contents and recoverable live
  progress. Retry through supported controls after the blocker ends. Reuse
  interruption/disk-full cases for any changed publication path.
- Have a fresh evaluator complete one representative recovery and identify the
  game/card, selected copy and result. Record interventions and blocked choices,
  including actual picker/focus behavior on the claimed host. Service calls
  alone do not establish the interaction.
- In the actual libretro frontend, earn newer progress after making a valid
  state. Try the older state manually and with automatic load enabled and
  disabled. Exercise protection settings, a Pak and a running cartridge clock.
  Verify the message and durable contents after a fresh process. Distinguish
  deliberate rollback from unintended loss. Restrict unsafe automatic restore
  until a protective path qualifies. Keep one frontend writer and test both
  same-game archive aliases and different games with identical member names.
- Across upgrades, check cartridge and Pak files independently of checkpoints.
  Distinguish a temporary session slot from persistent states. Verify compatible
  continuation and safe refusal outside the supported build scope, retaining
  ordinary progress and a usable recovery route.

Keep transaction variants in focused service tests and use a complete UI
journey for interaction evidence. M5-05 repeats the applicable journey from the
shipped package. This refines existing recovery acceptance without adding a
media format, conversion, checkpoint-history feature or release gate. Libretro
retains frontend-owned recovery.
