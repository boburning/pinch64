# Qt Quick and Slint reassessment

**Decision superseded — December 18, 2026.** The maintainer approved the
[single Slint cutover](../SLINT_MIGRATION.md), replacing the December 14 retain-Qt
decision and the conditional Qt work below. Use the [current future-work routing](../SLINT_MIGRATION.md#future-roadmap-work)
for implementation; no further framework-selection checkpoint is required.
The original comparisons, measurements, source pins and reproduction records
remain historical evidence.

## December 14 disposition — retain Qt Quick

The [Windows evidence and reproduction](../../frontend/slint-qualification/WINDOWS.md)
supersede the deferral below. Both UIs handle this CPU-frame workload on
hardware. Slint achieved a smaller working set and earlier window creation
with a considerably narrower screen set. The observed desktop response
differences are too small relative to sampling resolution to justify a
rewrite. No experiment here requires native image sharing.

The approved Qt plan below remains actionable. The existing player has
already absorbed the Windows update workaround, staged deployment, scanout
handoff, archive selection, controller navigation, diagnostics, settings,
card management and save recovery. The probe still depends on the C++
adapter and a hand-maintained unsafe ABI. The missing card serial on
resumption illustrates a real cost to both approaches. Direct Rust access
could remove that duplication only after service extraction, lifetime and
shutdown tests, and replacement of the integration tests. The conditional
migration inventory below remains substantial before Windows and Linux
acceptance, even if the smaller stage is attractive. The [policy refresh](../../frontend/slint-qualification/DEPENDENCIES.md#windows-trial-refresh-december-14)
also leaves adoption blocked. Retaining Qt does not depend on assuming those
upstream issues will persist.

The comparison under #370 is complete. After [integrated verification](https://github.com/boburning/pinch64/pull/1000#issuecomment-7706957139),
the isolated source, adapter, build inputs and lock were retired in one cleanup.
The [archive index](../../frontend/slint-qualification/README.md) pins each reproduction
revision, including the [merged source](https://github.com/boburning/pinch64/tree/e6346eb3c74084f2896d1654caa9bf81a144d9de),
and preserves the dated results. Do not add experimental CI or port more
screens. Reopen only for a measured unmet D13 need. M5-05 still owns delivered
packages and notices. Android remains separate.

## Historical assessment

The remainder preserves the December 13 decision inputs and proposed work
as of that date. December 13, 2026, maintainer timezone. Research baseline:
`4db407e1ff2c94b262cd42e745048ab9657e50ae`. This assessment accompanies the
isolated [Slint qualification experiment](https://github.com/boburning/pinch64/blob/401eccd4dbf381abe71942bcd6537a5b1940610e/frontend/slint-qualification/README.md)
under [M4-09 / #370](https://github.com/boburning/pinch64/issues/370).

## Decision and evidence status

**Recommendation: defer the permanent framework decision until the bounded
native comparison and the concrete dependency-policy findings below are resolved.
Keep Qt as the authoritative product frontend during that comparison.** This is outcome 3 from the reassessment,
not an approval to maintain two product frontends or a finding that either
framework is unsuitable.

The evidence supports a serious Slint candidate. It does not yet establish a
material reduction in total ownership cost at Pinch64's intended presentation,
input, recovery and deployment boundaries. Conversely, Qt's possible future
native Vulkan integration does not establish a performance benefit in today's
CPU-frame player. The decisive missing result is a comparable packaged,
integrated Slint journey on one capable primary Windows host, including actual
native presentation, the cost of the application bridge and representative
interactions. Separately, the exact Slint graph fails existing dependency policy
on unmaintained notices and unadopted license expressions; a native pass cannot
waive that result. The second desktop host limits eventual acceptance as explained
at the bounded checkpoint; it does not create an expanding research gate.

The bounded experiment and its execution record are separate from replacement
acceptance. The experiment must not be interpreted as a second product or as
completion of M4-09. D13 remains the accepted direction until the decision is
resolved. The maintainer must approve a production migration or removal of Qt.
No Android device qualification or optional M6 feature becomes a new PC beta gate.

The existing implementation matters because replacement and requalification
are future costs. Past engineering expenditure is not itself a reason to retain
Qt. Similarly, reducing application C++ is useful only if the resulting backend,
deployment and update obligations produce a net recurring benefit.

### Findings that change the decision

1. Gopher64's Slint interface is a launcher/configuration surface. Desktop
   gameplay uses a separate process and SDL3/Vulkan window; Android uses a
   separate SDL activity. It does not demonstrate game composition inside Slint.
2. Pinch64's working Qt player reads renderer scanout into CPU memory, copies it
   into a Qt image and presents that image. A migration can begin with the same
   CPU-frame contract; zero-copy is not an entry requirement.
3. Qt's direct Vulkan-device/image APIs are a real integration advantage if
   transfer cost warrants using them. They still require explicit lifetime,
   synchronization and update qualification. Slint's WGPU integration is credible
   but introduces an extra native-image adapter for Granite.
4. The current application is substantially more than a prototype. Ordinary
   save ownership, conflicts, recovery copies, import, Controller Paks, input
   settings and diagnostics must survive any migration. Most of their Rust
   implementation should be retained.
5. Slint has free semantic test and agent-inspection facilities. A paid testing
   product is not a prerequisite. Internal/versioned APIs still carry update
   obligations.
6. The isolated Slint graph does not pass Pinch64's dependency policy. Five
   unmaintained notices affect actual Linux/build paths, with no semver-compatible
   lockfile refresh that clears them. This is a concrete ownership issue, not a
   discovered vulnerability or evidence that the framework is unusable.

## Baseline and method

The audit read `AGENTS.md`, the development/review contract, D13, `FRONTEND.md`,
`ARCHITECTURE.md`, `GRAPHICS_STRATEGY.md`, the implementation and product plans,
frontend qualification, the Qt sources, and current #370 discussion. Relevant
owners remain #370 (player), #12 (Android), #41 (packages), #10 (attributable
cost), #11 (pacing/audio), #35 (input) and #36 (progress). These are existing
work packages, not a new parallel roadmap.

Evidence is classified as:

| Class | What it establishes |
| --- | --- |
| Source inspection | Behavior implemented at a pinned revision; not a runtime or performance claim. |
| Upstream documented capability | A supported or experimental API/path exists; not a Pinch64 qualification. |
| Local execution | Only the recorded fixture, build, host and backend actually exercised. |
| Prior Pinch64 evidence | The linked historical candidate and named host; not an automatic pass on this candidate. |
| Proposal/hypothesis | A next experiment or expected benefit that remains to be demonstrated. |

Slint research is pinned to **1.19.1**, upstream
`5d235f5fbf237c74d18c1c6af4dd1821fe46acd0`. The Qt baseline is **6.12.1**,
matching the repository's SDK and CI. Rust is **1.100.1**. Gopher64 research
uses **`be57a6cc83333660bb93b33a5dd257353e267528`**. The experiment keeps its
own lockfile and does not change the root workspace dependency graph.

### What the current Qt implementation actually owns

`pinch64-qt` is a Rust application adapter without a Qt SDK dependency in its
Cargo manifest. Its worker owns session requests, the host session, frame
exchange, audio production and ordinary progress. `pinch64-host` supplies
ordinary-save storage primitives; `pinch64-qt/src/progress.rs` orchestrates the
player's progress. `pinch64-sdl` supplies reusable SDL integration and
input/settings persistence. C++ adapts observations and requests to Qt; QML
supplies the player presentation and interaction.

In `player.rs::step`, the worker advances the field, synchronizes progress,
delivers audio, moves `take_frame()`'s RGBA storage into the latest output and
notifies the GUI outside the lock. In `player.cpp::poll`, Qt copies the borrowed
pixels before the callback ends. `GameView::updatePaintNode` creates a texture
from that image when its revision changes. The UI graphics API can differ from
the guest's Vulkan device. That separation is useful for fallback but does not
remove scanout readback or UI upload on a GPU presenter.

The renderer already has native-image handoff and retention facilities used by
the libretro path. Their existence is useful preparation, not a completed Qt
or Slint image-sharing adapter. Do not equate RDRAM host import, scanout readback,
CPU image copies and display upload; they are different costs.

Qt deliberately presents the N64 aperture as 4:3 because a scanout buffer can
contain only a field's rows. Preserve that display geometry in the comparison
rather than fitting the raw buffer aspect. Match its coalesced frame notification
and separate SDL service cadence so an avoidable scheduling difference does not
masquerade as toolkit overhead.

The baseline includes raw/ZIP opening and cancellation, per-game and per-port
settings, keyboard/gamepad mapping, hotplug behavior, ordinary save locks and
conflict detection, backups with receipts, recovery generations, imports,
Pak allocation/swap workflows, temporary state actions, diagnostics and scoped
accessibility. Replacing a short Open/Pause demonstration would leave much of
this functionality behind.

Historical Qt evidence includes Windows and Linux real-renderer workflows and
SDK-free staging. It also contains real defects and repairs. In particular,
[#966](https://github.com/boburning/pinch64/pull/966) changed Windows update
scheduling after visible delivery could stall while guest work continued.
[The subsequent measurement](https://github.com/boburning/pinch64/issues/370#issuecomment-7683413167)
reported all 600 fields reaching Qt's swap signal in each timer launch, versus
zero synchronization/swap signals in each explicit DXGI launch. This is evidence
of a real integration obligation and its scoped repair, not a Qt-versus-Slint
benchmark or physical display-latency result.

## Gopher64: applicable lessons and limits

The inspected lockfile resolves Slint 1.19.1, winit 0.30.13, wgpu 30.0.2 and
SDL 3.4.22. Its manifest's Slint range begins at 1.16; use resolved versions when
reproducing the build.

| Concern | Gopher64 implementation | Meaning for Pinch64 |
| --- | --- | --- |
| Desktop launch | Slint starts a child process running the cartridge. | Demonstrates a useful launcher; avoids integrated gameplay composition. |
| Game window | SDL creates the Vulkan window and supplies the surface to Granite WSI. | One explicit gameplay owner is a useful pattern. A second player window is not Pinch64's requested interface. |
| Game pixels | paraLLEl-RDP scanout is sampled by a render pass on the Granite WSI device. | Direct GPU presentation is demonstrated in source independently of Slint. |
| Game overlays | SDL_ttf-derived textures join the Granite pass. | Does not demonstrate rich Slint overlays or Slint-controlled modal focus. |
| Input/audio | SDL services and gameplay loop; hotplug and pause pumping are explicit. | Reuse ownership lessons, not process-global implementation assumptions. |
| Android | Slint NativeActivity launches SDLActivity; Kotlin overlays provide touch controls. | Shared Slint launcher code does not prove a shared integrated player surface. |
| Activity recreation | The gameplay activity finishes when Android supplies saved activity state without the live emulator. | Pinch64 must preserve its own documented recovery promise. |
| Build | C/C++, Granite, SDL, SDL_ttf, generated bindings, JNI and Gradle remain. | Rust UI integration does not remove all native tooling or platform adapters. |

Primary evidence: [desktop launch](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/src/ui/gui.rs#L619-L700),
[game presentation](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/parallel-rdp/interface.cpp#L754-L924),
[SDL/WSI adapter](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/parallel-rdp/wsi_platform.cpp),
[Android activity](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/android-project/app/src/main/java/io/github/gopher64/gopher64/N64Activity.kt),
[build](https://github.com/gopher64/gopher64/blob/be57a6cc83333660bb93b33a5dd257353e267528/build.rs).
No Gopher64 implementation was copied into Pinch64.

## Comparative engineering assessment

| Requirement | Qt Quick | Slint | Decision consequence |
| --- | --- | --- | --- |
| Rust application integration | Current C ABI, C++ model and QML boundary work; duplicate declarations and conversion are real maintenance. | Generated Rust UI bindings can remove the application C++ layer after service extraction. | Measure the actual retained adapter, not an assumed Rust-only system. |
| Existing renderer | Current CPU scanout path is implemented. Native Vulkan device/image adoption is documented. | CPU RGBA images fit existing output. GPU composition accepts WGPU textures; Granite needs another adapter. | Compare CPU paths first. Native integration only becomes decisive at a demonstrated requirement. |
| GPU ownership | Native Qt APIs expose device, image and render-thread boundaries. | WGPU manual configuration can share a WGPU device/queue; native import needs a HAL/external-memory design. | Both need precise queue, layout, retention, completion and teardown contracts. |
| Pacing and latency | Independent worker is implemented; historical Windows delivery failure shows presentation can still stall. | Independent worker is possible; a Rust API does not guarantee redraw or responsiveness. | Measure actual delivery and input effects, not UI timer frequency. |
| SDL3 services | Existing main-thread service/poll integration and worker/audio split. | Can reuse those services under a Winit GUI owner; must qualify polling, modality and focus. | Do not move SDL event pumping to an arbitrary worker or run two window owners. |
| Fullscreen, resize and overlays | Integrated player and tests exist. | Framework supports them; Pinch64 interaction evidence must be produced. | Preserve game content and input state through transitions. |
| Controls and future screens | Custom QML, models and existing dialogs; substantial tested surface. | Custom declarative controls, models, animations and virtualized content are available. | Neither is disqualified for libraries, achievements or diagnostics. Evaluate representative layouts, not all future features now. |
| Brand and typography | Existing native theme implements approved tokens and fallback fonts. | Can implement the same tokens and components; renderer/font behavior needs inspection. | Retain brand references and licensed assets; a technical spike is not a new visual direction. |
| Accessibility and localization | Qt metadata, translation and native assistive bridges; existing partial evidence. | AccessKit on Winit, semantic properties and translation facilities; Android assistive parity unestablished here. | Custom controls still need roles, names, focus and actions. PC basics remain required; expanded M6 scope stays separate. |
| UI automation | QtTest/native access APIs and existing journey tests. | Free internal semantic tests and developer MCP, separate from paid UI Testing. | Exact-pin internal APIs and keep agent tooling out of released builds. |
| Android | Shared QML is the accepted but incompletely qualified direction; platform services remain. | NativeActivity/android-activity and Skia backend; desktop FemtoVG choice does not carry over identically. | Evaluate build/storage/lifecycle architecture now; device acceptance stays with #12. |
| Build and package | Separate SDK acquisition, CMake/Rust coordination and QML/plugin deployment. | Cargo UI build can simplify setup; Skia/native dependencies and OS packaging may remain costly. | Compare clean and cached setup separately and count installed runtime assets. |
| Update stability | Native Qt interfaces have no source/binary compatibility guarantee. | WGPU/Winit integrations are explicitly unstable; internal testing may change in patch releases. | Isolate adapters and qualify pinned upgrades whichever framework wins. |
| Licensing/cost | Open-source Qt modules and their notices fit evaluation within existing project policy. | GPLv3 option is available for the complete GPL-compatible work. | Neither requires buying a framework license for this investigation; inspect actual dependency notices. |
| Current dependency readiness | Existing root graph and policy remain unchanged by this audit. | Separate graph fails five unmaintained notices and the existing license allow-list. | Root `Required` cannot certify a workspace it does not include; resolve or explicitly review the actual obligations before adoption. |
| Autonomous development | Existing evidence and build recipes; multiple language tools and platform SDKs. | Typed Rust integration and semantic inspection are promising; new DSL/backend knowledge and migration reviews cost time. | No agent-productivity winner has yet been measured. |

Framework capabilities above come from the primary-source list below. These
are engineering considerations, not weighted scores masquerading as measurements.

### Presentation choices

**CPU frames:** retain the instance-owned renderer and bounded latest-frame
handoff. Create UI-owned image memory before returning borrowed data. Coalesce
wakeups so a stalled UI does not accumulate frames. Keep audio, save completion
and guest timing independent. This is the least invasive comparison and a valid
shipping approach when measured budgets are met.

**Qt native Vulkan:** use a compatible existing/adopted device, create the
texture wrapper on the scene-graph thread and retain producer resources until
the consumer finishes. Qt's `fromNative` does not own the underlying image.
Qt rendering into a host-owned target through `QQuickRenderControl` is another
documented arrangement, with additional input and scheduling obligations.

**Slint native GPU:** the evaluated Vulkan-capable integration route is versioned WGPU.
Slint's upstream texture example establishes composition on a shared WGPU
device. Its Servo example includes native Vulkan import beneath WGPU, providing
credible prior art. It is not a portable Granite integration already available
to Pinch64. Compare a shared-device design with supported external-memory
handoff; do not casually mix independently created device handles. A private
Skia integration or custom SDL/Slint backend adds permanent maintenance and needs
a demonstrated reason before adoption.

Slint also publicly supports borrowed OpenGL textures, constrained to its
rendering context and window lifetime. That is another credible adapter route,
not direct Granite/VkImage acceptance or a reason to add a second mandatory
graphics experiment. [Borrowed texture API](https://docs.slint.dev/latest/docs/rust/slint/struct.BorrowedOpenGLTextureBuilder)

For either native experiment, document required device features/extensions,
format and usage, queue synchronization, image layouts, producer completion,
consumer retirement, maximum in-flight resources, resize/hide behavior and
resource generations. Test stale work during close/reopen and surface loss.
Do not require a CPU round trip simply to validate readiness, and do not trade
guest-visible ordering or progress safety for a presentation benchmark.

At 60 frames/s, RGBA8 payload per full transfer is 18.4 MB/s at 320x240,
73.7 MB/s at 640x480, 497.7 MB/s at 1920x1080 and 1.99 GB/s at 3840x2160.
These are arithmetic illustrations, not measured bandwidth or a forecast of
Pinch64 traffic. Enlarging a native scanout in the UI does not make its uploaded
image 4K. Use actual scanout dimensions and count synchronization independently.

## Practical qualification and remaining measurement

The experiment is isolated from the root workspace and reuses the existing
Rust player worker through its existing application boundary. Its README and
[execution record](../../frontend/slint-qualification/EVIDENCE.md) identify
exactly which operations are implemented, exercised,
blocked or still proposed. The temporary reuse of a Qt-named Rust adapter must
not be presented as a completed framework-neutral extraction.

The comparison host is a provisioned Linux cloud environment. Software Vulkan
executes the real paraLLEl-RDP shaders; software UI rendering can establish
pixels/composition and scoped interaction. Neither qualifies hardware GPU cost,
physical input/audio, display scanout, or Windows behavior. Setup failures are
recorded as environment/build results, not toolkit capability failures.

This execution surface rejects Unix socket creation with `EPERM`; Xvfb could
not establish a display. Native window focus, compositor presentation and
fullscreen transitions therefore have a concrete environment blocker. No
attempt was made to bypass that restriction. Offscreen semantic actions and
software-rendered captures are useful narrower evidence.

The workflow uses the repository-authored cartridge fixture with SHA-256
`454575a400b772f6a35aad657d5dfe4fd88903879f0641c1bd5f6bbb59cf019f`
and isolated writable data. Semantic activation finds real UI controls, invokes
their actions and waits for completed worker state. A native picker, OS focus
transfer, real controller reconnection and physical audio need their own scoped
paths; synthetic events are not native interaction evidence.

### Executed Slint integration

The isolated Slint candidate builds without a Qt SDK and places actual
paraLLEl-RDP pixels inside its own window content, with an overlapping pause
interface. It reuses the unchanged production Rust worker and its progress,
settings, input/audio and renderer facilities. The small C++ observation shim
includes the existing authoritative ABI header; it deliberately does not
duplicate the complete application observation layout.

The scoped semantic journey exercises Open, real red output, a routed A press
that produces green output, synthetic window deactivation that releases A and
returns the output to red, Pause with stable guest fields, an overlay capture,
resize/fullscreen requests, Resume, a routed B press and safe End. These are
actual UI actions and completed worker observations. Resize/fullscreen requests
in the testing backend do not establish native transitions.

Independent review exposed two adapter defects beyond the original journey:
Slint's Return key needed translation to the production Enter/Start encoding,
and a close immediately after accepted Open could consult stale Home state.
The repaired candidate adds routed Return press/release and punctuation checks,
defers closing to a current production observation, handles opening cancellation,
and keeps a refused close available for recovery. Focused reproduction covers
immediate Open/Close and a save-blocked close. These are adapter corrections,
not changes to the production session or guest machine.

Ordinary progress is checked against an independent fixture-derived byte
expectation. Fresh SRAM is erased to `0xff`; boot wraps its first word from
`0xffffffff` to zero, and B increments it to one. A second process loads that
save, advances at boot and through B, and ends at three. The remainder stays
erased. Whole-save hashes are checked, not only a status message or one counter.

A separate conflict journey replaces the isolated ordinary-save bytes with a
known external value while paused. End is refused and the player remains
paused with a visible save block. **Copy saves and end** invokes the production
recovery operation, preserves the external save, copies the entire live save
with its completion receipt, and reaches Home only after completion. This
qualifies that representative failure/recovery path, not the full existing
progress/Pak/import workflow cohort.

The staged stripped executable also completes the journey outside the build
directory with development tools and SDK environment variables removed. Its
system/native runtime dependencies remain prerequisites; the result is not a
standalone release-package qualification. The exact binary/source identities,
checks, captures, failed attempts and remaining native gaps are in the
experiment's [execution record](../../frontend/slint-qualification/EVIDENCE.md).

### Executed Qt baseline

The [scoped execution record](2026-12-13-frontend-results.json) preserves the
Qt observations and warm build commands. The unchanged production Qt 6.12.1
frontend built in Release mode against the
same pinned Rust services and paraLLEl-RDP revision as the Slint experiment.
Qt SDK downloads matched the four hashes in `qt-player.yml`; their combined
download size was 187,788,359 bytes. This is SDK acquisition size, not installed
player size or a repeatable clean-build cost.

The existing Qt workflow passed **23 checks, zero failures and zero skips**
through CTest using `QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software`.
CTest elapsed time was 25.18 seconds; that is a test duration, not a toolkit
performance comparison. The workflow includes actual guest pixels, pause and
return, restart, setup and Pak behavior, rejected saves, external-save conflict,
recovery copy/import and cartridge-clock conflict. Its SDL disk sink exercises
audio delivery without claiming a physical audio endpoint.

CMake deployment produced **150,824,564 regular-file bytes in 144 files**,
excluding symlink entries, using the current deployment recipe. It included
Qt/QML runtime libraries and ICU. The minimal SDK did not include `lconvert`,
so translation deployment was skipped; this is not a complete release package.
The unmodified deployment contains XCB, and an attempted offscreen launch
correctly failed because that platform plugin was not deployed. Native XCB
launch remains blocked by the host's socket restriction.

A separate copy with the SDK's **125,504-byte offscreen test plugin** launched
from an arbitrary `/tmp` working directory while the entire Qt SDK directory
was renamed unavailable and development tools were absent from `PATH`. Every
observed Qt/QML mapping came from the staged copy, with no SDK/build-tree module
mapping. It initialized the real lavapipe renderer, remained active, persisted
the fixture's 32,768-byte ordinary save and exited successfully after SDL
handled SIGTERM. This establishes a scoped SDK-independent deployment probe,
not native package acceptance. The local Mesa runtime remained available.

Reproduction uses the existing Qt README's dependency setup, then:

```sh
cmake -S frontend/qt -B target/qt-qualification \
  -DCMAKE_PREFIX_PATH="$QT_SDK" -DCMAKE_BUILD_TYPE=Release -DPINCH64_QT_TESTS=ON
cmake --build target/qt-qualification --parallel 3
QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software \
  ctest --test-dir target/qt-qualification --output-on-failure
cmake --install target/qt-qualification --prefix "$QT_STAGE"
```

`QT_SDK` and `QT_STAGE` designate task-specific absolute directories. A normal
native host should exercise the unmodified staged application with its intended
desktop plugin. The supplemental offscreen plugin above is solely the disclosed
adaptation for this host, not a proposed production deployment change.

The tested Qt executable SHA-256 is
`2ac30cc137129cf3aa1b186e1755f383a979ac50ecff1dc88b75e91a528c6793`;
the workflow executable is
`19de39441f1fc99d831529232bc1f5b5b5ba6ae65aca3c835336d03e0ee31616`.
Both come from the stated research baseline. Main subsequently advanced through
`2470f6d` with CPU-cache accounting changes; no frontend or review-policy files
changed in that interval. The recorded runs are not retroactively claims about
that later machine revision.

### What is and is not compared

The practical runs establish integration and reproducibility at the named
software paths. They do **not** provide equivalent full-product workloads or a
framework performance ranking. The experiment's execution record supplies its
source/binary identity, completed operations, failure attempts and limitations.

| Requested quantity | Evidence from this investigation |
| --- | --- |
| Real renderer/UI composition | Executed with lavapipe and software UI rendering; guest-dependent pixels and overlays are observed. |
| Frame-transfer structure | Source-verified CPU scanout, ownership copy and UI image update; native GPU upload/synchronization timing unmeasured. |
| Presentation latency/pacing and GPU use | No native compositor or hardware device on this host; unmeasured, not inferred from test duration. |
| CPU/memory/startup | Diagnostic process observations are not paired equivalent-workload measurements; no comparative conclusion. |
| Clean/incremental build and CI cost | Both implementations build. Initial provisioning/cache state and concurrent compilation confound clean/edit rebuild costs. Serial no-change observations are below; no CI or overall build-cost winner is established. |
| Installed size/distribution | Qt deployment bytes measured with limitations above; prototype bytes are a narrower implementation and cannot establish equivalent-product savings. |
| Integration/maintenance | Current boundaries and retained service behavior inspected; removing the experimental C shim and measuring a representative change remain proposed. |

Initial missing native development packages, the unavailable display, the
original stage's missing offscreen plugin, and any probe-oracle corrections are
environment or experiment results. They are not omitted from the record or
presented as framework defects.

Before the review repairs, after compilation stopped, six serial warm no-change commands alternated in
Qt/Slint, Slint/Qt and Qt/Slint pairs. Neither command compiled or linked code.
All succeeded. Qt wall observations were **0.269, 0.164 and 0.164 seconds**;
Slint observations were **0.365, 0.264 and 0.315 seconds**. Process-launch/wait
overhead is included, and this cloud host is not physically dedicated. This
shows that both prepared build loops recognize unchanged inputs promptly;
the subsecond difference does not establish a meaningful ownership advantage.
It is not a substitute for acquisition, clean compilation or an actual UI-edit
rebuild comparison. The raw command/results record is linked above.

### Dependency disposition before adoption

A separate [dependency review](../../frontend/slint-qualification/DEPENDENCIES.md)
checked the isolated graph with the repository's cargo-deny 0.22.3 and unchanged
`deny.toml`. Source provenance passed. Advisories and licenses failed, with the
same five advisory findings reproduced for the actual Linux target. The checked
RustSec database revision is `9af89d8dc6de67777f9d58b78106c8add835ea2b`.

| Locked dependencies | Finding | Why a lockfile refresh is insufficient |
| --- | --- | --- |
| `zvariant` 5.15.1, `zbus_names` 4.3.5, `zvariant_derive` 5.15.1 | Unmaintained notices RUSTSEC-2026-0370, -0371 and -0372 | Slint's Linux Winit integration and AccessKit/AT-SPI require the zbus 5 family; replacement APIs moved into zbus 6. |
| `pin-utils` 0.1.1 | Unmaintained notice RUSTSEC-2026-0441 | Slint compiler/macros use `spin_on`, whose latest version retains this dependency. |
| `chrono` 0.4.46 | Unmaintained notice RUSTSEC-2026-0543 | Slint core requires chrono 0.4; the advisory covers all versions. |

These are informational **unmaintained** notices enforced by existing policy,
not a reported vulnerability in the checked output. Current primary crate
metadata confirms that relevant Slint, `spin_on` and AccessKit packages were
already at their latest stable versions. Resolving the old major-version edges
requires upstream integration work or a specifically justified policy
disposition; adding a newer direct dependency does not remove those edges.

License failures are missing policy allowances, not a detected incompatibility.
Slint offers `GPL-3.0-only` among its alternatives; root currently allows
`GPL-3.0-or-later`. Other new expressions include BSD-2-Clause, BSD-3-Clause,
ISC and BSL-1.0. Adoption requires deliberate selection, notices and source
delivery review. A paid Slint license is not inferred to be necessary. The
selected PC feature trees do not build Skia; all-target lockfile entries must
not be counted as its measured PC build cost.

#370 owns this concrete dependency disposition alongside the native trial.
Prefer a supported maintained upstream integration; assess any narrow exception
through the existing independent-review policy. A permanent private fork or
removal of needed accessibility to obtain a green check is not an established
ownership saving. No advisory ignore, root policy relaxation or dependency
replacement was made. The research can be published as a draft while these
obligations remain open; it is not policy-qualified product adoption.

### Reproducible paired measurement protocol

Use the same source baseline, compiler/release profile, fixture bytes and input
sequence, renderer settings, output dimensions, audio policy, window size,
display mode and host power configuration. Record graphics device/driver and
actual UI backend. Run serially without another compiler or benchmark competing
for resources. Preserve failed launches and timeouts in the result set.

| Quantity | Collection and interpretation |
| --- | --- |
| Worker/renderer cost | Existing guest-time/work and renderer observations; no frontend-speed claim from total game speed alone. |
| Frame transport | Count actual readback, ownership copy, image update and GPU upload paths; instrument durations separately. |
| Presentation | Same start/end markers in both frontends, p50/p95/p99 and worst intervals, delivered/dropped/repeated frames, queue depth. UI property-set or swap callback is not photon latency. |
| Input response | Same routed logical press and guest-visible pixel change, with separate compositor and physical-display endpoints when available. |
| Contention | Repeat during pause-overlay animation, resize, focus/modal operations and controlled UI stalls; observe independent audio/worker health. |
| CPU/GPU/memory | Whole process plus relevant child processes; steady RSS/peak, CPU time, attributable GPU work; no GPU percentage without a named counter. |
| Startup | Process launch to ready Home and to first actual game frame; cold and warm runs separated. |
| Build | Dependency acquisition, clean compile, no-change build and one representative UI edit measured separately with cache state and parallelism. |
| Distribution | Installed files plus runtime/plugins/fonts and notices; launch from arbitrary working directory without development SDK paths. |
| Maintenance | Same modest control/focus change in each frontend with review, rebuild and semantic test; record touched boundaries and failures. |

Use repeated alternating pairs sufficient to expose normal run variation; use
the existing player measurement protocol for representative sustained runs.
Do not add a permanent all-host/per-PR benchmark matrix. The current testing
contract delegates numeric release budgets to M5-04; this audit does not claim
those numbers already exist. For this decision, first record repeated Qt
baseline ranges and measurement resolution, then freeze the paired comparison
method before inspecting Slint results. Report any regression outside the
baseline's repeat range separately from its practical consequence. Such a
regression needs attribution and an explicit tradeoff decision, rather than
being silently labeled equivalent. A smaller prototype executable is not
evidence of a smaller equivalent product.

### The bounded decision checkpoint

The remaining runtime comparison is one integrated candidate, not an expanding
framework contest. It runs alongside the explicit dependency disposition above;
neither replaces the other. The owning work package is **M4-09 / #370**, consuming
cost observations from #10/#11. The next claimed verification slice should build the
experiment's `native-gpu` configuration: **Slint 1.19.1, Winit, FemtoVG/WGPU,
CPU RGBA image input**, with an explicit Vulkan UI backend on the tested PC.
This uses a stock backend, avoids requiring a Skia source build for the first
desktop comparison, and leaves the documented WGPU native-image route available
for a later measured need. It is a candidate, not an adopted production stack;
text quality, runtime dependencies and backend support still earn acceptance.
The environment selector can fall back to a native software renderer when GPU
initialization fails. The next result must record the actual renderer and API;
a successful window launch or requested Vulkan setting is insufficient. This
candidate's Linux feature set enables X11; native Wayland is not qualified.

The smallest decisive next host is **one capable authorized Windows x64 runner**,
with the current Qt 6.12.1 baseline measured on that same host and the same
authored cartridge. The owner's reference PC is useful for claims about its
GPU/display, but access to it is not a prerequisite for routine qualification.
The experiment README supplies the build and journey
commands. Exercise actual in-window output plus pause overlay, routed input,
native focus/modal return, resize/fullscreen, safe End/recovery and staged launch.
Record frame-delivery and present/compositor timing with the same endpoints;
physical scanout is a separate claim. Check one representative UI-control change
and package rebuild to assess the proposed maintenance saving. No work is
scheduled on the owner's machine by this document.

Use a capable Linux runner for the same native slice when available. An
unavailable second native host does not invalidate the first host's architectural
evidence or create a new exhaustive matrix. It limits the recommendation's
scope; Linux build/package and preserved-behavior acceptance remain required
before retiring Qt for the promised PC product. Android preparation remains a
source/build/lifecycle assessment, with Android release evidence separate.

Select **Slint** if its actual dependency graph has a resolved, reviewed policy
disposition and the candidate demonstrates the integrated journey and
semantics, preserves progress/input/audio contracts, has a reproducible staged
launch, satisfies the frozen same-host presentation comparison without a
material unattributed regression, and shows a concrete recurring ownership
benefit after all adapters are counted. The remaining full migration must be enumerated and bounded. A
credible CPU-frame path is sufficient if its measured envelope meets requirements.

Select **Qt as the permanent direction** if the current path meets those needs
and Slint introduces unresolved critical interaction/recovery limits, an
unjustified custom graphics/windowing subsystem, or no material overall
ownership improvement after the scoped comparison. In that case retire the
candidate and execute the Qt improvement plan below. Revisit only for a concrete
new unmet requirement, not on a recurring toolkit-review schedule.

An effectively tied scoped comparison, with no demonstrated material ownership
benefit, ends the experiment in favor of retaining Qt and retiring the spike.
Do not keep adding screens or backends to manufacture a winner. If the primary
native comparison cannot be executed, keep outcome 3 explicitly blocked on that
runtime result and archive the bounded candidate for the next authorized runner;
continue the existing Qt delivery path. Missing hardware is neither evidence
against Slint nor justification for indefinite parallel feature development.

Keep **deferred** only for a named missing result with an executable next step,
owner and expected observation. The current host comparison and dependency
disposition are the named unresolved items. They are not permission for broad
Slint feature development. Continue shared services and
necessary Qt player corrections; avoid discretionary expansion of framework-
specific screens until the checkpoint is resolved.

## Implementation plans

### Work that is useful regardless of the selection

1. Keep application/session/progress policy in Rust and preserve existing public
   diagnostic/libretro boundaries. Inventory UI-specific declarations separately
   from reusable services before changing crate names.
2. Make the CPU-frame delivery cost observable at both worker and presenter.
   Retain precise host/backend labels and bounded latest-frame behavior.
3. Keep feature acceptance with the existing input, pacing and persistence
   owners. Use a parity inventory of concrete operations and failure outcomes.
4. Keep dependency setup and packaging reproducible. Separate cache/download
   savings from compilation cost and installed application requirements.

### If Qt is retained

| Slice | Action | Completion evidence |
| --- | --- | --- |
| Bridge ownership | Audit the existing C ABI's lifetime, enum and layout declarations. Generate genuinely duplicated declarations or use a maintained bridge only when a small trial reduces total cost. Avoid a CXX-Qt migration solely to replace one acronym. | Focused contract checks and the unchanged real player journey; no Rust policy duplicated in C++. |
| Build/deployment | Reuse the pinned Qt archive hashes and CMake deployment path. Keep native prerequisites explicit, cache SDK/dependency downloads and isolate build outputs. | Reproducible Linux/Windows installed launch without SDK/source-tree paths; runtime and notice inventory. |
| Interaction reliability | Preserve the Windows update-timer repair and test native focus, compact/enlarged layouts, modality and controller routing on the affected backend. | Actual interaction and completion evidence, not only state/property assertions. |
| Presentation | Measure scanout/copy/upload and UI contention before adding sharing. Evaluate one native Vulkan route only if it addresses the measured limiting cost. | Attributable improvement with equivalent pixels, recovery, fallback and resource lifetime. |
| Tests and agents | Keep most policy tests in Rust; retain a small real UI journey plus semantic inspection and useful failure captures. | A normal player change can be developed and reviewed without owner-machine-only setup. |
| Android preparation | Exercise the proposed Qt/Rust build and storage/lifecycle interfaces before broad Android screens. | Named build/model findings; device qualification remains #12. |

### If Slint is approved

This is a conditional plan, not authorization to start production migration.
Resolve the exact dependency-policy findings above through maintained upstream
inputs or a justified, independently reviewed disposition before adopting the
Slint graph. Root CI does not cover this separate research workspace.

1. **Baseline the parity inventory at the approved candidate.** Map every current
   user operation and failure outcome to a retained service and replacement UI
   check. Keep completed and pending evidence distinct. Include raw/ZIP open,
   cancelled/ambiguous open, per-game settings, four ports/Paks, mapping/hotplug,
   save conflicts/retry/copy/import, state actions and diagnostics. Track relevant
   Qt/service safety and behavior fixes after this baseline and reconcile that
   delta before cutover; discretionary new screens do not expand the inventory.
2. **Expose the existing Rust application service.** Move only the Qt-independent
   worker/application adapter behind a Rust API with the same request completion,
   output and resource lifetime semantics. Keep the Qt wrapper working during the
   transition. Do not rebuild persistence, input policy, a generic frontend plugin
   system or the guest machine. Eliminate the spike's temporary C bridge when
   the Rust consumer exists and is qualified.
3. **Adopt one stock Slint desktop backend.** Start from Winit and the measured
   CPU-image presentation configuration. Use a GPU renderer appropriate to the
   qualified desktop; the software experiment is not automatically the product
   renderer. Pin compiler/runtime/test versions together. A different Android
   renderer is an adapter choice, not a second application service.
4. **Port the player before optional screens.** Implement approved theme tokens,
   reusable accessible actions, dialogs, status/error presentation and the game
   view. Preserve focus, input release and completed-operation behavior. Port
   recovery and Pak workflows as coherent slices with their original Rust tests
   and fresh UI evidence. Move translations and text scaling with controls.
5. **Qualify packaging and lifecycle.** Produce Linux and Windows packages, check
   licensed runtime assets and fresh-profile/upgrade behavior, and exercise the
   same user journey outside the development environment. Keep Android grants,
   lifecycle, audio focus, surface recreation and JNI with explicit adapters;
   do not copy Gopher64's activity-recreation compromise.
6. **Make the cutover explicit.** After the migration candidate has applicable
   parity including subsequent relevant fixes, independent High review and
   required CI, obtain the maintainer's
   approval for the default switch and Qt removal. Update D13, the frontend
   guide, build/package entry points and issue ownership in one reviewable
   delivery. Retire Qt UI, bridge, SDK jobs and superseded tests after the
   replacement qualifies. Retain shared Rust tests and historical evidence.

Rollback before cutover is simply continued Qt operation using unchanged data
formats. Avoid running both writers against one profile. During a staged
migration, preserve existing formats and recoverable originals; any necessary
format change needs its own compatibility plan. A failed UI migration must not
force a save downgrade or deletion. After cutover, a tagged known-good Qt build
can remain a recovery artifact without maintaining a second feature branch.

Native GPU work is conditional and separately bounded under #10/#8. If needed,
compare Slint's WGPU/manual-device route and a supported native import adapter;
prove queue/image lifetime and resource recreation on the actual desktop paths.
Do not change paraLLEl-RDP or accepted guest semantics solely to fit a UI toolkit.

## Risks and mitigation

| Risk | Applies to | Consequence | Mitigation / owner |
| --- | --- | --- | --- |
| Hypothetical graphics advantage decides the frontend | Both | Wrong lifetime choice based on an unimplemented path | Matched CPU comparison; conditional native probe, #10/#370. |
| Current behavior disappears in the rewrite | Slint migration | Progress loss, input regressions, inaccessible recovery | Concrete parity inventory, retained Rust services, incremental UI evidence, #35/#36/#370. |
| Duplicate event/swapchain ownership | Slint integration or Qt native change | Freeze, latency, lost focus or invalid resources | One GUI/event owner, explicit SDL main-thread pumping and resource contract. |
| Readback/upload cost grows | Both CPU paths | Higher latency, power or memory use at actual enhanced output sizes | Measure real scanout dimensions and cost; native route only on evidence. |
| Native API churn | Qt native interfaces / Slint WGPU-Winit/testing | Broken upgrades and recurring adapter work | Small pinned adapters, exact internal test versions, focused update checks. |
| Current Slint graph fails existing policy | Slint | Unresolved maintenance and notice obligations before adoption | Resolve the five active unmaintained notices and scoped license choices; preserve unchanged policy and explicit findings, #370. |
| Skia/native build fallback erases setup savings | Slint | Higher CI time/disk and platform complexity | Compare selected features, cache and clean source-build route; avoid unnecessary renderers. |
| Qt SDK/deployment remains expensive | Qt | More setup and release maintenance | Reuse hash-pinned modules, cache downloads, package manifests and isolated builds. |
| Desktop evidence is generalized to Android | Both | Broken grants, recovery, touch or assistive behavior | #12 owns actual Android acceptance; investigate early without gating PC. |
| Software backend timing is sold as hardware performance | Both | Invalid architectural conclusion | Record endpoint/backend and leave GPU/display metrics unmeasured. |
| Prototype/tester exposes a release-only control surface | Slint experiment | Product behavior and developer tools become mixed | Build semantic/MCP tooling only in explicit development configuration. |
| Source/brand/license assumptions | Both | Incorrect distribution or loss of provenance | Retain existing private-brand boundary and exact dependency notices, #41. |
| Evaluation expands indefinitely | Both | Two product frontends and delayed beta | One candidate/checkpoint; adopt or retire after the specified missing result. |

## Proposed repository and Project follow-through

These are proposed changes for the existing owners, not claims that acceptance
has passed or that their Project statuses were changed by this audit.

| Owner | Proposed update |
| --- | --- |
| D13 / `FRONTEND.md` | Link this evidence and the bounded checkpoint. Keep Qt authoritative until an approved decision; explicitly separate CPU baseline from possible native graphics benefit. |
| M4-09 / #370 | Track the isolated candidate, actual operation/evidence inventory, dependency disposition and remaining matched host comparison. Do not close the parent or rename it to Slint prematurely. |
| M3-07 / #10 with M4-04 / #11 | Own comparable transport/presentation costs and contention. A new frontend cannot claim a CPU/RSP emulation speedup without attribution. |
| M4-02 / #35 and M4-03 / #36 | Preserve their current acceptance and reuse their services; identify any migration UI checks against the same operations. |
| M4-05 / #12 | Record selected bridge/backend, storage grants, lifecycle and assistive evidence gaps; no new PC device gate. |
| M5-05 / #41 | Add the chosen framework's reproducible installed artifact and notice checks after the checkpoint. Preserve normal upgrade/recovery acceptance. |
| Project #3 | Keep parent packages open. Give the bounded evaluation its own card only if it needs independent ownership/status. Verification means remaining named host evidence; it does not mean the framework switch is approved. |

The repository's Project status-label workflow is the supported route when
Projects API access is unavailable. A label is a requested transition; verify
the workflow before reporting the resulting Project state. This audit does not
add a permanent framework-selection process or an Android prerequisite to PC beta.

## Primary framework sources

- [Slint 1.19.1 release](https://github.com/slint-ui/slint/releases/tag/v1.19.1),
  [CPU image API](https://docs.slint.dev/latest/docs/rust/slint/struct.Image),
  [WGPU integration](https://docs.slint.dev/latest/docs/rust/slint/wgpu_30/),
  [pinned texture example](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/examples/wgpu_texture/lib.rs).
- [Slint's native Vulkan prior art](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/examples/servo/src/webview/rendering_context/vulkan.rs),
  [Cargo feature definitions](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/api/rs/slint/Cargo.toml),
  [backend/renderer guide](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backends_and_renderers.md).
- [Slint preliminary semantic tests](https://docs.slint.dev/latest/docs/rust/i_slint_backend_testing/),
  [developer MCP implementation](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/internal/backends/testing/mcp_server.rs),
  [separate commercial UI Testing guide](https://docs.slint.dev/latest/docs/slint/guide/development/ui-testing/).
- [Slint Android](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android/),
  [Android backend source](https://github.com/slint-ui/slint/blob/5d235f5fbf237c74d18c1c6af4dd1821fe46acd0/internal/backends/android-activity/lib.rs),
  [translations](https://docs.slint.dev/latest/docs/slint/guide/development/translations.md),
  [accessibility properties](https://docs.slint.dev/latest/docs/slint/reference/common/).
- [Qt 6.12 graphics-device adoption](https://doc.qt.io/qt-6.12/qquickgraphicsdevice.html),
  [native Vulkan image](https://doc.qt.io/qt-6.12/qnativeinterface-qsgvulkantexture.html),
  [Vulkan import example](https://doc.qt.io/qt-6.12/qtquick-scenegraph-vulkantextureimport-example.html),
  [render control](https://doc.qt.io/qt-6.12/qquickrendercontrol.html),
  [native API compatibility](https://doc.qt.io/qt-6.12/native-interfaces.html).
- [Qt accessible controls](https://doc.qt.io/qt-6.12/qml-qtquick-accessible.html),
  [Qt Quick Test](https://doc.qt.io/qt-6.12/qtquicktest-index.html),
  [Android lifecycle](https://doc.qt.io/qt-6.12/android-how-it-works.html),
  [Windows deployment](https://doc.qt.io/qt-6.12/windows-deployment.html).
- [SDL3 event pumping](https://wiki.libsdl.org/SDL3/SDL_PumpEvents),
  [polling](https://wiki.libsdl.org/SDL3/SDL_PollEvent),
  [Slint license choices](https://slint.dev/get-started),
  [Qt module licensing](https://doc.qt.io/qt-6/licensing.html).

Upstream documentation describes capabilities, not measured Pinch64 results.
Pinned repository source and the local execution record control any concrete
implementation or qualification claim in this assessment.
