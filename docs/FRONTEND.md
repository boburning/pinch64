# Standalone frontend direction

## Decision and current baseline

[D13](DECISIONS.md#d13-frontend-delivery-boundaries) selects Slint for the
[standalone player](../crates/pinch64-slint/README.md). Windows is the
primary desktop integration target. Linux has its own package and host
checks. Android follows with separate platform qualification. The SDL3
desktop and Kotlin Android diagnostics remain runnable.

Use the [standalone contract](ARCHITECTURE.md#standalone-ui-and-presentation)
for ownership and the [qualification record](TESTING.md#frontend-integration-qualification)
for tested scope. The [decision checkpoint](#decision-checkpoint) links the
completed desktop migration and its evidence. Keep earlier Qt measurements
attached to their original builds.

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
from the v3.1 upstream brand palette specimen. The [player theme](../crates/pinch64-slint/ui/theme.slint)
owns the colors used by Slint. Keep quiet charcoal-plum and cream surfaces, coral
or deep red for the primary action, a dedicated focus color, and separate
divider and interactive boundary roles. Use Inter Display and Inter where
available and keep the platform UI font and its sizing as the fallback. Use
the intended 4:3 game aperture, distinct play and pause focus, native file
selection, and text alongside semantic color. Keep the layout adaptive to
available space, with touch and controller behavior based on actual input
capabilities. The prototype supplies design evidence for later roadmap owners.

System follows the desktop. The optional AMOLED appearance uses true black
for large surfaces and the approved dark mark, text and action colors.
System contrast takes priority over both choices. Keep Fluent’s controls
and the player theme together when changing appearance. Recheck the
Diagnostics editor and live system changes when upgrading Slint.

For player actions, start with [WrappedButton](../crates/pinch64-slint/ui/button.slint)
so enlarged or translated labels can reflow. Use Button for a measured
single line. Reserve the filled primary treatment for a clear next step
such as Open game. In an editor that saves immediately or offers an
optional export, use `emphasize` to distinguish Done or Save report
without competing with keyboard focus. A custom row
with its own input rules can reuse ButtonFace for hover, focus and held
feedback. Keep one accessible target per action and preserve its identity
as the layout changes.

Give a setting one `caption` and one `value`. The shared `ActionLabel`
aligns them at the reading edges, stacks them when space runs out and
provides the single name. Keep both in the release check if the displayed
value can change under a held key. Use `PanelSurface` for an overlaid
panel. Keep the right edge of an `ActionList` clear for Fluent’s scrollbar
and the cues for more content above and below. [Inspect the results](TESTING.md#inspect-the-slint-player)
in software and on the affected desktop.

| Input | Authority | SHA-256 |
| --- | --- | --- |
| `pinch64_brand_v3.1_creative.zip` | Private masters, editable marks, provenance, source lock and export tooling | `00379235d623e792a16bf1b6006df1c2ec85670044bcc047a98e3a6fbd83bb6b` |
| `pinch64_brand_v3.1_production.zip` | Manifested generated production variants and platform handoff | `ce2d0812ec180672477999632b8782129c1d363bd647a714ef45b36833dac883` |
| `Pinch64-v03(1).zip` | Private historical prototype, research, workflow references and browser evidence | `a63868778ddd11c08cb019e9c8a40a50915e5c316a1f886fac563a8cd1d1fa3d` |
| `pinch64_v3.1_qualification_report.md` | Scope and results of the brand-package checks | `17306dd5ddb8c371c7fbfd4b9c010bf64306f2c49e6c59e5cbdfae40be3a98df` |

Keep source archives, creative history, campaign artwork and private previews
outside the software tree. The [desktop player](../crates/pinch64-slint/README.md)
embeds the light and dark marks, window icon and empty Home illustration.
High contrast uses live product text and omits the illustration. Keep the
game picture, controls, status and recovery messages clear of decorative art.
The separate [artwork plan](ARTWORK.md) owns optional game art.

### Brand permissions

On 22 December 2026 the owner confirmed authority and approved the following
v3.1 files for the public Pinch64 repository and desktop builds, with artwork
rights reserved. See [COPYING.md](../COPYING.md), also shipped with the player.
These are unmodified, manifest-verified exports from the production package.
Paths on the left are relative to its `runtime/` directory. The Slint assets
are in [ui/brand](../crates/pinch64-slint/ui/brand) under their original filenames.

| Production file | Use |
| --- | --- |
| `icons/pinch64-256.png` | Slint window icon |
| `icons/windows/pinch64.ico` | Windows MSVC executable resource |
| `icons/linux/hicolor/scalable/apps/pinch64.svg` | [AppImage icon](../tools/package/appimage/pinch64.svg) |
| `wordmarks/pinch64-flat.svg`, `wordmarks/pinch64-flat-dark.svg` | Light and dark headers |
| `illustrations/mascot-384.png` | Empty Home with space beside the actions |

The Shell P icons and path-based lettering derive from editable artwork.
The mascot is a selected AI-generated or AI-edited illustration exported
with the production opacity correction. No font files are included. Keep
the source lock, generation and editing history, and export recipes with
the private originals. To rebrand a build, replace the files above and
update the accompanying notices. A runtime override leaves packaged icons
and embedded assets intact. This approval does not cover other artwork,
additional distribution contexts or trademark clearance.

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

The migration removed the application C ABI and Qt SDK/deployment
boundary while retaining the working Rust services and player behavior.
The [implementation contract](SLINT_MIGRATION.md#3-slint-specific-implementation-contract)
records the audited build, input, lifecycle and presentation requirements.
Measure latency and package size, check deployment and verify resource
ownership in the integrated player.

| Candidate | Disposition and reason |
| --- | --- |
| Slint | The integrated desktop UI uses a Rust service that builds independently of Slint. Verify gameplay, input, modal behavior and persistence in the real application. |
| Qt Quick/QML | Superseded in December 2026. Preserve the earlier behavior, dated measurements and published source obligations. |
| Tauri and other web shells | Useful candidates for web-heavy application requirements. An integrated native player still needs its own presentation, focus, overlay and lifecycle evidence. They are not selected for this rendering-focused product; this is not a claim that a web shell cannot host an emulator. |
| Flutter and other cross-platform toolkits | Reconsider for a concrete unmet requirement with a working native-renderer and Rust integration. Sharing UI code alone does not establish lower total integration cost. |
| egui, immediate-mode and other Rust-native UI toolkits | Remain possible tools for a justified diagnostic view. Do not add a second product UI or an intermediate frontend before Slint. |
| Separate platform-native product interfaces | A contingency for demonstrated platform needs, particularly Android if the shared direction cannot satisfy its requirements. Do not build parallel complete interfaces in anticipation of an unproven limitation. |

Slint's versioned native extensions have explicit stability limits. Isolate the
required physical-key adapter, record selected versions and targets, and qualify
updates. Direct WGPU image sharing is separate measured work; it is not a
prerequisite for the initial RGBA presenter. Keep the UI boundary in Rust.

## Player architecture

Use the [standalone UI and presentation contract](ARCHITECTURE.md#standalone-ui-and-presentation).
[`pinch64-player`](../crates/pinch64-player/README.md) owns application
commands, observations, lifecycle and recovery. `pinch64-slint` owns the executable, compiled
UI, view models, native input/dialog integration and presentation adapter.
Reuse shared host services and the existing worker. Keep toolkit types out of
durable state and preserve independent libretro/headless dependency boundaries.

See the [graphics strategy](GRAPHICS_STRATEGY.md#frontend-entry-points) for
the conditional native-image probe against the CPU-frame baseline.

## Delivery through existing work packages

| Stage | Owner and dependencies | Completion |
| --- | --- | --- |
| Maintain the integrated desktop player | [M4-09 / #370](https://github.com/boburning/pinch64/issues/370), using M2/M3 and M4 services. | Recheck affected behavior in the real game view, including audio, input, modal ownership and lifecycle. Preserve the [cutover evidence](#decision-checkpoint). |
| Preserve the normal journey | M4-09 with M4-01/02/03/04 and M4-08. | Keep Open, play, pause, return, progress/Pak, imports/exports and recovery on the same Rust services. Direct open works offline without an account or optional M6 features. |
| Prepare and deliver Android | [M4-05 / #12](https://github.com/boburning/pinch64/issues/12), with existing platform owners. | Qualify Android's own build, activity, storage, lifecycle, audio and input contracts under the shared Rust/Slint direction. Keep build, model and optional AVD evidence distinct from device results. Android acceptance stays separate from desktop. |
| Deliver and maintain packages | [M5-05 / #41](https://github.com/boburning/pinch64/issues/41), with M5-04 performance evidence. | Verify installed Slint packages, matching source and notices. Preserve published Qt and ICU sources. Keep existing zero-cost channels and current CI gates until their replacements are delivered. |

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
Rust capability/settings model. M4-09 covers the normal display workflow.
For the first PC beta, M4-08 reports the fixed setting, native 1× by default.
[D32](DECISIONS.md#d32-delivery-boundaries) assigns the later Auto controls
to M6-27. M6-20 adds optional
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

[#1577](https://github.com/boburning/pinch64/pull/1577) integrated the single
Slint desktop player and retired the Qt application, bridge and delivery
wiring. The [W0–W6 plan](SLINT_MIGRATION.md#5-work-packages-and-execution-order)
and [A01–A20 matrix](SLINT_MIGRATION.md#6-final-acceptance-matrix) describe
the cutover. [#370 records its completion](https://github.com/boburning/pinch64/issues/370#issuecomment-7881362762).
Maintain current build and release instructions alongside implementation changes.

Record actual versions, host/backend, engine configuration, operations and
results against the applicable [qualification checks](TESTING.md#frontend-integration-qualification).
Distinguish implemented, tested, merged and released. Correct plans against
source evidence, keep blocked host checks visible and finish independent work.

Do not require zero-copy presentation by name. Existing CPU scanout can be a
useful first integration, but qualify its measured copies/readbacks, latency,
memory and output behavior at the intended settings. A pixel-buffer demo alone
does not establish an efficient long-term GPU path. Retain the renderer and its
guest contract unless a separate measured need justifies changing them.

## Primary evidence

Use these sources for framework capabilities and limitations. Measure
Pinch64 separately. The Qt references document the earlier design.
The [migration source index](SLINT_MIGRATION.md#9-source-index) records the
adopted direction. Check the pinned versions when updating the player.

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
