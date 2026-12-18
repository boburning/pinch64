# Standalone frontend direction

## Decision and current baseline

[D13](DECISIONS.md#register) now selects the [Slint big-bang migration](SLINT_MIGRATION.md)
approved on December 18, 2026. Windows remains the primary desktop integration
target and Linux remains a target. Stop starting, extending or merging
Qt/QML-specific product work; reconcile active claims under
[M4-09 / #370](https://github.com/boburning/pinch64/issues/370) and preserve reusable
Rust service changes for the migration. Android follows with its own platform
qualification. SDL3 desktop and Kotlin Android diagnostics remain runnable paths.

The [native Qt player](../frontend/qt/README.md) is still the implemented baseline
until the single cutover. Its build commands, working behavior and
[qualification evidence](TESTING.md#frontend-integration-qualification) remain
valid for that implementation; they do not authorize further Qt feature work
or establish Slint qualification. The [target architecture](ARCHITECTURE.md#standalone-ui-and-presentation)
and migration acceptance define the replacement.

## Product design and brand sources

Standalone play starts with a local cartridge image. Make Open game reachable
from a clean launch without a library, catalog, account or network access.
Add recents and eligible recovery only when supplied by the actual session and
identity services. Keep ordinary saves, manual snapshots, recovery points,
accessories and separate-runtime progress distinguishable. Show actions and
restrictions in the relevant game or session. Keep preview scenarios, fictional
games and illustrative capability records in the historical prototype.

The v0.3 prototype is the visual and interaction reference. Its effective
interface colors are in `DESIGN.md` and the active theme in `style.css`, separate
from the v3.1 upstream brand palette specimen. The native [theme](../frontend/qt/Theme.qml)
owns the values used by Qt. Keep quiet charcoal-plum and cream surfaces, coral
or deep red for the primary action, a dedicated focus color, and separate
divider and interactive boundary roles. Use Inter Display and Inter where
available and keep the platform UI font and its sizing as the fallback. Use
the intended 4:3 game aperture, distinct play and pause focus, native file
selection, and text alongside semantic color. Keep the layout adaptive to
available space, with touch and controller behavior based on actual input
capabilities. The prototype supplies design evidence for later roadmap owners.

| Input | Authority | SHA-256 |
| --- | --- | --- |
| `pinch64_brand_v3.1_creative.zip` | Private masters, editable marks, provenance, source lock and export tooling | `00379235d623e792a16bf1b6006df1c2ec85670044bcc047a98e3a6fbd83bb6b` |
| `pinch64_brand_v3.1_production.zip` | Manifested generated production variants and platform handoff | `ce2d0812ec180672477999632b8782129c1d363bd647a714ef45b36833dac883` |
| `Pinch64-v03(1).zip` | Private historical prototype, research, workflow references and browser evidence | `a63868778ddd11c08cb019e9c8a40a50915e5c316a1f886fac563a8cd1d1fa3d` |
| `pinch64_v3.1_qualification_report.md` | Scope and results of the brand-package checks | `17306dd5ddb8c371c7fbfd4b9c010bf64306f2c49e6c59e5cbdfae40be3a98df` |

Retain these source archives with the maintainer outside the software tree.
Derive public application resources from the production package only after
permission is recorded. Select only the variants each platform uses. In ordinary
UI, prefer the functional light and dark wordmarks and native app icon, with a
small optional mascot at first launch or in About. The illustrated title and
campaign art belong in optional promotional contexts. For local evaluation,
`--brand-dir` accepts the extracted production `runtime/` directory without
changing the application bundle. Default builds use a text wordmark and platform
icon behavior. The separate [artwork plan](ARTWORK.md) owns optional game art.

### Brand permissions

The software license covers original code. Public use of the supplied marks,
mascot, promotional art and their derivatives requires the owner to record
authority and scope. Keep the current brand archives, embedded previews and
captures containing that art private. The packages document generated or
AI-edited imagery with selected inputs and alpha/export recipes. Editable mark
and layout sources have their own provenance. Record verified human
contributions and the sources, service terms and permissions that apply to
each family. Preserve factual credits without assuming ownership of every
generated element. See the [U.S. Copyright Office guidance](https://copyright.gov/newsnet/2025/1060.html).

Consider [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) for eligible
non-mark illustrations where the owner can grant rights. It permits
redistribution and modification with attribution and disclosure of changes,
including commercial use. Record applicable sources and contributors before
publication. Handle project names, symbols and official endorsement separately
so forks can rebrand. Check provenance and redistribution terms for incoming
art, fonts and icons. The handoff includes no font binaries. Bundling Inter
would require upstream version and [SIL OFL notices](https://github.com/rsms/inter/blob/master/LICENSE.txt).

On December 10, 2026 the [USPTO PINCH PARK record](https://tmsearch.uspto.gov/search/search-results/50217338)
for serial 50217338 was pending and awaiting examiner assignment. The listed
goods and services in classes 009 and 041 include downloadable and online game
software. Keep the working name and carry the lead into a broader similarity
and marketplace review before a public identity rollout. Federal record
screening leaves common-law, state, international and design searches open.
See the [USPTO clearance guidance](https://www.uspto.gov/trademarks/search/comprehensive-clearance-search-similar-trademarks).

### Workflow contracts carried forward

- [Input and accessories](https://github.com/boburning/pinch64/issues/35)
  owns one conflict policy for direct remaps, swaps and resets to inherited or
  default bindings. A reset must preserve or resolve any resulting conflict.
- [Ordinary progress recovery](ARCHITECTURE.md#recovery-and-optional-resources)
  uses M4-03's existing persistence owner; M4-09 owns the in-app choice,
  cancellation, retry and safe-end journey. Apply the
  [recovery acceptance](TESTING.md#ordinary-save-recovery-journey) to its
  declared standalone scope.
- [Optional library](https://github.com/boburning/pinch64/issues/419)
  owns selection when filters change. Retain the visible target identity
  explicitly or update selection, inspector and actions together.
- [Multiplayer](MULTIPLAYER.md) owns room and agreement freshness. Replacing room
  identity invalidates obsolete join and compatibility outcomes together.
- [Expanded accessibility](https://github.com/boburning/pinch64/issues/423)
  owns fuller controller navigation, localization and device qualification.
  M4-09 still owns basic accessible operation of the first journey.

## Rationale and alternatives

The selected migration removes the application C ABI and Qt SDK/deployment
boundary while retaining the working Rust services and player behavior.
The [implementation contract](SLINT_MIGRATION.md#3-slint-specific-implementation-contract)
records the audited build, input, lifecycle and presentation requirements.
Neither documentation nor framework reputation proves latency, package size,
deployment behavior or correct resource ownership; qualify the integrated player.

| Candidate | Disposition and reason |
| --- | --- |
| Slint | Selected for the replacement. Use a Slint-independent player library and one integrated Slint frontend. Prove actual gameplay/input/modal behavior early, then port the remaining implemented workflows and retire Qt in the same final integration change. |
| Qt Quick/QML | Superseded direction; current implemented baseline until cutover. Preserve its behavior/evidence and published source obligations, but stop new Qt-specific work and do not maintain a second product frontend. |
| Tauri and other web shells | Useful candidates for web-heavy application requirements. An integrated native player still needs its own presentation, focus, overlay and lifecycle evidence. They are not selected for this rendering-focused product; this is not a claim that a web shell cannot host an emulator. |
| Flutter and other cross-platform toolkits | Reconsider for a concrete unmet requirement with a working native-renderer and Rust integration. Sharing UI code alone does not establish lower total integration cost. |
| egui, immediate-mode and other Rust-native UI toolkits | Remain possible tools for a justified diagnostic view. Do not add a second product UI or an intermediate frontend before Slint. |
| Separate platform-native product interfaces | A contingency for demonstrated platform needs, particularly Android if the shared direction cannot satisfy its requirements. Do not build parallel complete interfaces in anticipation of an unproven limitation. |

Slint's versioned native extensions have explicit stability limits. Isolate the
required physical-key adapter, record selected versions and targets, and qualify
updates. Direct WGPU image sharing is separate measured work; it is not a
prerequisite for the initial RGBA presenter. Do not add CXX-Qt or expand the
application C ABI that the migration removes.

## Architecture to build toward

Use the [standalone UI and presentation contract](ARCHITECTURE.md#standalone-ui-and-presentation).
Refactor the existing Rust player into `pinch64-player` for application commands,
observations, lifecycle and recovery. `pinch64-slint` owns the executable, compiled
UI, view models, native input/dialog integration and presentation adapter.
Reuse shared host services and the existing worker. Keep toolkit types out of
durable state and preserve independent libretro/headless dependency boundaries.

See the [graphics strategy](GRAPHICS_STRATEGY.md#frontend-entry-points) for
the conditional native-image probe against the CPU-frame baseline.

## Delivery through existing work packages

| Stage | Owner and dependencies | Completion |
| --- | --- | --- |
| Migrate the integrated desktop player | [M4-09 / #370](https://github.com/boburning/pinch64/issues/370), consuming existing M2/M3 and M4 services. | Execute [W0–W6](SLINT_MIGRATION.md#5-work-packages-and-execution-order), proving the real game view, audio, input/modal ownership and lifecycle before the remaining screens. Complete [A01–A20](SLINT_MIGRATION.md#6-final-acceptance-matrix) and retire the active Qt product in one final integration change. |
| Retain and complete the normal journey | M4-09 with M4-01/02/03/04 and M4-08. | Port existing Open, play, pause, return, progress/Pak, imports/exports and recovery behavior through the same Rust services. Preserve offline/account-free direct open. Optional M6 features do not become migration prerequisites. |
| Prepare and deliver Android | [M4-05 / #12](https://github.com/boburning/pinch64/issues/12), with existing platform owners. | Use the shared Rust/Slint direction while qualifying Android's own build, activity, storage, lifecycle, audio and input contracts. Build/model checks and optional AVD execution retain their evidence limits; missing Android coverage does not gate the desktop cutover. |
| Deliver and maintain packages | [M5-05 / #41](https://github.com/boburning/pinch64/issues/41), with M5-04 performance evidence. | Replace active Qt delivery wiring with Slint packages, source/notices and installed-artifact verification. Preserve published Qt source obligations. Keep existing zero-cost channels and current CI gates until their replacements are delivered. |

The [package and updater plan](IMPLEMENTATION_PLAN.md#package-and-updater-qualification)
owns the $0 delivery routes, direct Android APK identity and native installation
adapters. These reuse the selected frontend and shared Rust services; Android
storage grants, lifecycle and progress must survive an actual package upgrade.

[M2-07 / #454](https://github.com/boburning/pinch64/issues/454) owns production
session commands, completion, observations and reproducible failures. The Slint
journey must use those production operations where available and add actual UI
interaction evidence under the [agent-control roadmap](AGENT_TESTING.md).
M4-09 owns basic accessible operation and M6-23 owns expansion and localization.

## Optional library artwork

[M6-19 / #419](https://github.com/boburning/pinch64/issues/419) owns the
[production artwork stages](ARTWORK.md). Shared Rust application services
resolve source/match, acquire in the background and manage cache/overrides;
The frontend displays local image references and their actual availability. Keep entries
and launch usable before artwork arrives. Use stable missing-art presentation,
offline cached images and accessible local selection/correction, with explicit
user choices preserved through refresh.

Original box art, custom covers, heroes, logos, gameplay screenshots and title
screens have different roles. Present the selected region/source where useful
and preserve meaningful composition and readable titles. Provider authentication,
search and naming conventions stay out of UI components. This optional feature does not
expand M4-09's initial journey or require an artwork service in headless/libretro.

## Enhancement controls

Use the [enhancement delivery map](ENHANCEMENTS.md#delivery-map) and the shared
Rust capability/settings model. M4-09 presents qualified resolution/Auto and
normal display behavior as their existing owners deliver it. M6-20 adds optional
appearance, aspect, pack and capture workflows; M6-25 adds revision-qualified
game modifications. Optional speed controls and advanced progress conveniences
remain separate slices with their existing owners, not new beta gates.

Show requested and effective values, global inheritance versus per-game override,
Auto source/reason, unsupported combinations and reset. Distinguish internal
render resolution from output size; native widescreen, expanded view, stretch
and crop need accurate labels. A preference can be unavailable, launch-only or
restart-required. Explain that boundary before applying it, preserve progress
and newer requests, and confirm the result through the shared session. Do not
expose a working-looking control based on hypothetical backend support.

Appearance reset must not silently change patch/cheat identity or save ownership.
Returning to original game behavior can require restart or compatible restore.
Reuse the same actions for accessible UI, controller shortcuts and agent control;
keep shared policy out of UI components. Headless/libretro do not gain a toolkit dependency or
a second set of frontend-owned controls.

## Decision checkpoint

The December 18 owner decision approves the [Slint migration](SLINT_MIGRATION.md)
and supersedes the direction in the [December 14 follow-up](audits/2026-12-13-frontend-reassessment.md).
Its measurements remain dated evidence. The retired Slint probe remains a
[research archive](../frontend/slint-qualification/README.md), not production
scaffolding or a reason to repeat framework selection.

Stop new Qt-specific work and reconcile existing claims/PRs with #370 before
continuing. Preserve candidate branches, useful Rust changes and verification
records. Implement one Slint replacement; remove the active Qt application,
bridge and delivery wiring together at cutover. Existing build/check/release
commands stay accurate until changed by implementation.

Record actual adopted versions, host/backend, engine configuration, operations
and results against the migration acceptance. Distinguish implemented, tested,
merged and released. Correct plan details when source evidence requires it;
keep blocked host checks visible and finish independent work.

Do not require zero-copy presentation by name. Existing CPU scanout can be a
useful first integration, but qualify its measured copies/readbacks, latency,
memory and output behavior at the intended settings. A pixel-buffer demo alone
does not establish an efficient long-term GPU path. Retain the renderer and its
guest contract unless a separate measured need justifies changing them.

## Primary evidence

These sources support capabilities and limitations, not a Pinch64 benchmark.
The Qt sources describe the retained implementation and historical comparison;
they do not authorize new Qt integration. The [migration source index](SLINT_MIGRATION.md#9-source-index)
records the adopted direction. Recheck relevant version deltas during implementation.

- [Qt existing graphics device](https://doc.qt.io/qt-6/qquickgraphicsdevice.html)
  and [Vulkan texture integration](https://doc.qt.io/qt-6/qnativeinterface-qsgvulkantexture.html):
  native device/image adoption, thread and lifetime obligations.
- [Qt native interfaces](https://doc.qt.io/qt-6/native-interfaces.html):
  source/binary compatibility limitations.
- [CXX-Qt](https://kdab.github.io/cxx-qt/book/): Rust/Qt integration and the scope
  of regular platform testing.
- [Qt Quick Test](https://doc.qt.io/qt-6/qtquicktest-index.html) and
  [accessible Qt Quick](https://doc.qt.io/qt-6/accessible-qtquick.html): available
  testing and accessibility mechanisms; custom controls still need semantics.
- [Slint wgpu integration](https://docs.slint.dev/latest/docs/rust/slint/wgpu_30/),
  [CPU images](https://docs.slint.dev/latest/docs/rust/slint/struct.Image), and
  [Android](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android/):
  selected rendering and application integration paths, subject to qualification.
- [Slint testing and headless MCP](https://github.com/slint-ui/slint/blob/v1.19.1/internal/backends/testing/README.md):
  distinguish semantic tests without pixels, headless software screenshots and
  native host evidence. No paid GUI testing product is required.
