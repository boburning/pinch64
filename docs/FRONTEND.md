# Standalone frontend direction

## Decision and current baseline

The December 9, 2026 revision of D13 selects **Qt Quick/QML for the product
frontend, shared Rust application/session services, and a narrow native
presentation boundary**. Windows is the primary desktop integration target;
Linux remains a desktop target. Shared QML components with platform-appropriate
layouts are the preferred Android direction, subject to qualification. The
[current host scope](TESTING.md#current-host-verification-scope) still governs
progress and support claims.

This replaces the planned egui product UI and the assumption of a separate
Kotlin product UI. At the inspected [baseline](https://github.com/boburning/pinch64/tree/5d7e5a44a1a17c3d30ece0efdeb911b92d6b4ee7),
the SDL3 desktop diagnostic and Kotlin Android diagnostic exist; egui and the
Qt product frontend do not. Retain useful diagnostic paths and qualified SDL
input/audio services while the product integration is developed. Remove
superseded paths when their actual consumers and evidence have a replacement,
without maintaining several complete product frontends.

The [first native player](../frontend/qt/README.md) implements the initial
standalone integration. Retail compatibility, production performance and Android
support require their own evidence. M4-09 owns implementation and
qualification; issues and Project #3 own live status.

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
source-fit game presentation, distinct play and pause focus, native file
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
- [Optional library](https://github.com/boburning/pinch64/issues/419)
  owns selection when filters change. Retain the visible target identity
  explicitly or update selection, inspector and actions together.
- [Multiplayer](MULTIPLAYER.md) owns room and agreement freshness. Replacing room
  identity invalidates obsolete join and compatibility outcomes together.
- [Expanded accessibility](https://github.com/boburning/pinch64/issues/423)
  owns fuller controller navigation, localization and device qualification.
  M4-09 still owns basic accessible operation of the first journey.

## Rationale and alternatives

The choice prioritizes predictable gameplay presentation and maintenance of the
whole application. Qt's documented existing-Vulkan-device and image integration
fits the native paraLLEl-RDP/Granite direction more directly than an additional
graphics abstraction. Its SDK and Rust bridge are real costs to qualify and
contain. Neither documentation nor framework reputation proves low latency,
small packages, effortless deployment, or correct resource ownership.

| Candidate | Disposition and reason |
| --- | --- |
| Qt Quick/QML | Selected. Qualify integrated gameplay, overlays, native presentation, the Rust bridge, development setup and distribution before expanding the UI. Prefer shared desktop/Android components where actual platform behavior supports them. |
| Slint | Strongest alternative. Direct Rust integration, Android support, ordinary controls and translations make it a credible permanent frontend. Its documented wgpu integration requires shared device/queue ownership, while Pinch64 uses Granite/Vulkan. A small real-renderer integration demonstrating lower total maintenance cost could overturn the choice. No claim that Slint lacks emulator features, accessibility, or free automation. |
| Tauri and other web shells | Useful candidates for web-heavy application requirements. An integrated native player still needs its own presentation, focus, overlay and lifecycle evidence. They are not selected for this rendering-focused product; this is not a claim that a web shell cannot host an emulator. |
| Flutter and other cross-platform toolkits | Reconsider for a concrete unmet requirement with a working native-renderer and Rust integration. Sharing UI code alone does not establish lower total integration cost. |
| egui, immediate-mode and other Rust-native UI toolkits | Remain possible tools for a justified diagnostic view. Do not add a second product UI or require an intermediate egui implementation before Qt. |
| Separate platform-native product interfaces | A contingency for demonstrated platform needs, particularly Android if shared Qt cannot satisfy its requirements. Do not build parallel complete interfaces in anticipation of an unproven limitation. |

Qt native interfaces have explicit compatibility limitations. CXX-Qt is a
candidate maintained bridge, not an already-qualified Android dependency: its
documented regular CI covers desktop x86-64. Slint's version-specific wgpu
integration also has explicit stability limits. Record exact chosen versions,
supported targets and update checks at adoption rather than describing either
route as maintenance-free.

## Architecture to build toward

Apply the [standalone UI boundary](ARCHITECTURE.md#standalone-ui-and-presentation)
and reuse existing services instead of inventing a universal frontend framework.

| Owner | Responsibilities |
| --- | --- |
| Rust machine and renderer integration | Guest state/time, CPU/RSP/devices, required graphics effects and qualified restore. No UI object, window handle or toolkit type in canonical state. |
| Shared Rust application/session services | Launch resolution, settings policy, session operations, controller/Pak assignment, progress and recovery, capabilities and effective state. Reuse these services from standalone and appropriate diagnostic callers. |
| Qt Quick/QML | Screens, navigation, player-facing explanations, accessibility semantics, game view and overlays. Request operations and display their actual result; keep application policy in Rust. |
| Narrow Qt bridge and presentation adapter | Typed translation, thread handoff, resource lifetime and native graphics integration. Keep borrowed handles, synchronization and version-specific interfaces here. |
| Platform services | File grants/storage, input devices, audio devices and OS lifecycle. Reuse qualified SDL services where useful, with explicit event and focus ownership under Qt. |
| Libretro and headless adapters | Preserve their independent deployment and ownership contracts. Qt must not become a dependency of the core, headless tooling or libretro artifact. |

Keep ordinary save/settings identity and compatibility outside toolkit models.
Changing a screen or presentation library must not require an ordinary-save
migration. A toolkit replacement would still require UI work; isolation does
not promise a free migration or justify speculative wrapper layers.

## Delivery through existing work packages

| Stage | Owner and dependencies | Completion |
| --- | --- | --- |
| Qualify the first integrated slice | [M4-09 / #370](https://github.com/boburning/pinch64/issues/370), using runnable M2/M3 session and renderer behavior or representative fixtures. Coordinate graphics ownership with M3-04/05/06. | Before broad desktop screen work, establish a thin Rust bridge, the intended game view plus overlay, event/input/audio ownership, resource recreation, basic access and automation, and a packaged launch. Use the [frontend qualification](TESTING.md#frontend-integration-qualification). Do not wait for all of M3 or every later M4 service to finish. |
| Complete the normal player journey | M4-09 consumes M4-01/02/03/04 and M4-08 behavior as it becomes usable. | Open, play, pause, return, progress/Pak management and actionable recovery through the same Rust services. Preserve offline/account-free direct open. The optional M6 library, achievements, online services and advanced presentation are not prerequisites. |
| Prepare and deliver Android | [M4-05 / #12](https://github.com/boburning/pinch64/issues/12), with the existing M1/M3 preparation owners. | Investigate the Qt/Rust Android build and storage/lifecycle boundaries early, before extensive Android UI work. Shared QML remains preferred but unverified until exercised. Build/model checks and optional AVD execution retain their evidence limits; missing device/AVD coverage does not gate qualified PC work. Android release acceptance still requires its own actual path. |
| Deliver and maintain packages | [M5-05 / #41](https://github.com/boburning/pinch64/issues/41), with M5-04 performance evidence. | Extend the early packaging proof into reproducible artifacts, runtime/plugin deployment, notices, deliberate diagnostics and safe upgrade/recovery. Users do not need the development SDK. Keep dependency updates and relevant integration checks reproducible. |

The [agent-control roadmap](AGENT_TESTING.md) and
[M2-07 / #454](https://github.com/boburning/pinch64/issues/454)
owns production session commands, completion, observations and reproducible
failures. The UI consumes those operations and adds actual interaction evidence;
it does not introduce another session protocol or private test-only behavior.
Headless/service tests cannot establish that a visible control, focus transfer,
screen reader or gamepad navigation works. M6-23 retains deeper accessibility
and localization expansion; basic accessible operation stays in M4-09.

Build the initial UI around available behavior, with unavailable features
explicit. A representative renderer fixture can qualify an integration without
pretending a retail workload, save-state path or release has qualified.

## Optional library artwork

[M6-19 / #419](https://github.com/boburning/pinch64/issues/419) owns the
[production artwork stages](ARTWORK.md). Shared Rust application services
resolve source/match, acquire in the background and manage cache/overrides;
QML displays local image references and their actual availability. Keep entries
and launch usable before artwork arrives. Use stable missing-art presentation,
offline cached images and accessible local selection/correction, with explicit
user choices preserved through refresh.

Original box art, custom covers, heroes, logos, gameplay screenshots and title
screens have different roles. Present the selected region/source where useful
and preserve meaningful composition and readable titles. Provider authentication,
search and naming conventions stay out of QML. This optional feature does not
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
keep shared policy out of QML. Headless/libretro do not gain a Qt dependency or
a second set of frontend-owned controls.

## Decision checkpoint

Record the evaluated Qt modules, Rust bridge, native build inputs, rendering
path, host/backend and actual results in the owning issue/PR. Continue with Qt
when the intended path is understandable, meets the scoped player requirements
and has a sustainable build/distribution route. Keep unverified host claims
separate rather than blocking independent PC delivery.

Reconsider D13 if evidence shows substantial renderer surgery, a large permanent
interop subsystem, unacceptable presentation/input/access behavior, or an
unsustainable build/distribution burden. Use one bounded alternative evaluation
to resolve the actual failure. Slint needs real-renderer evidence; a native
Android alternative needs an actual Android limitation. Update D13 and its
owners with the result and remove failed experimental production paths.

Do not require zero-copy presentation by name. Existing CPU scanout can be a
useful first integration, but qualify its measured copies/readbacks, latency,
memory and output behavior at the intended settings. A pixel-buffer demo alone
does not establish an efficient long-term GPU path. Retain the renderer and its
guest contract unless a separate measured need justifies changing them.

## Primary evidence

These sources support capabilities and limitations, not a Pinch64 benchmark.
Recheck them and pin the adopted integration inputs during implementation.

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
  alternative rendering and application integration paths.
- [Slint Rust testing backend](https://docs.slint.dev/latest/docs/rust/i_slint_backend_testing/):
  preliminary free testing and agent inspection; distinguish it from the
  separately licensed system-testing add-on.
