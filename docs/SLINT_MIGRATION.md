# Pinch64 — Slint big-bang implementation plan

> **Reading this plan after the frontend change**
>
> This is the December 18 design and acceptance plan. The runner directions,
> versions and outstanding work below describe the starting point.
> Use the [desktop guide](../crates/pinch64-slint/README.md) for the player,
> [development guide](DEVELOPMENT.md) for current checks and
> [dependency guide](DEPENDENCIES.md) for source obligations, including
> earlier previews. The [behavior inventory](audits/2026-12-19-slint-player.md)
> links to the evidence for the integration. Check
> [#1577](https://github.com/boburning/pinch64/pull/1577) for the revision,
> independent review, combined checks and main verification.

**Approved direction — December 18, 2026.** This specification records the maintainer-approved Qt → Slint big-bang migration following the current Slint documentation audit and Gopher64 comparison. [M4-09 / #370](https://github.com/boburning/pinch64/issues/370) owns implementation. The migration and native Slint qualification are not yet delivered.

## Immediate runner direction

Stop starting, extending or merging Qt/QML-specific product work, Qt-only UI/test/polish or package-announcement qualification, and future application-bridge expansion. Active owners should checkpoint their claims, preserve useful branches and evidence, and release or retarget the slice through #370. Continue toolkit-independent core, host, input, progress, renderer, audio, headless and libretro work; coordinate changes to migration-owned interfaces.

The existing Qt build/test/package instructions describe the implemented baseline until replacement. Use them for necessary reproduction and existing checks, not as a queue for more Qt product investment. Keep current CI gates and published Qt/ICU source obligations until the implemented cutover replaces the relevant path. Prior Qt passes remain historical evidence; they do not complete Slint acceptance. The ordinary repository review/CI/merge rules remain in force.

## 1. Outcome, scope, and evidence

Replace the maintained Qt Quick desktop product with one integrated Slint player for Windows and Linux. Reuse the working Rust session, progress, input, audio, renderer, and execution services. Remove the application C ABI, C++/QML frontend, Qt SDK acquisition, Qt deployment, and Qt-specific current instructions in the same integrated change.

Use one integration branch and one final integration PR. Logical commits and parallel worktrees are useful; transitional coexistence on the working branch is acceptable. Do not ship a dual frontend, add rollout switches, preserve the old frontend ABI, build a rollback framework, or maintain a second launcher product. Internal interfaces may change freely. Retain meaningful existing application behavior and ordinary user data; rebuilding save/recovery behavior would create avoidable work.

The migration decision is supplied by the maintainer. Update D13 and current Qt directions accordingly. Repository review, Required CI, dependency policy, guarded merge, and post-merge verification still apply. The documentation review is complete enough to begin implementation; do not repeat a framework-selection investigation before writing code.

### Verified baselines

| Input | Inspected revision or version | Meaning |
| --- | --- | --- |
| Pinch64 main | `341e816202368597363320a095cc2a00ef580b11` | Current source and existing player behavior at the review |
| Slint latest stable release | `1.19.1`, released November 24, 2026 | Current official release checked December 18 |
| Slint tagged source | `5d235f5fbf237c74d18c1c6af4dd1821fe46acd0` (`v1.19.1`) | Reference for documentation/API discrepancies |
| Slint language edition | `1.19` | Explicit project setting; upgrading the library alone does not select it |
| Pinch64 Rust toolchain | `1.100.1` | Already exceeds Slint 1.19.1's documented Rust 1.95 minimum |
| Gopher64 comparison | `511f261f3a014eafb59db77e623594d0b4d12bab` | Architectural evidence; no code transplant or new performance benchmark |

Rebase the implementation on fresh main and record changes affecting this specification. Recheck the current stable Slint release and selected dependency graph at adoption. If the version changes, review the relevant API and release-note delta, update the evidence, and proceed. Do not silently use nightly documentation or a development branch.

Slint's current guide, language/UI references, Rust integration, platform, packaging, testing, tooling, licensing, and relevant source contracts were audited. The review covered all 145 pages in the version-tagged common guide/reference/tutorial tree, generated UI references, relevant Rust APIs and targeted implementation source. Alternative bindings/platforms were assessed for applicability; this does not claim exhaustive review of every generated foreign-language API symbol. Source inspection establishes API and ownership facts; native application behavior still requires implementation evidence.

## 2. Target architecture

### Two lean crates, one application process

| Location | Responsibility |
| --- | --- |
| `crates/pinch64-player/` | Rename/refactor the existing Rust Qt adapter into a Slint-independent standalone application library. Own commands, observations, session lifecycle, progress/recovery coordination, effective settings, worker coordination, and operation results. |
| `crates/pinch64-slint/` | Own the user-facing `pinch64` binary, generated UI, models and state projection, window/event loop, native input and dialog integration, and presentation adapter. |
| `crates/pinch64-slint/ui/` | Compile-time `.slint` screens and a compact reusable control/theme set. |
| Existing `pinch64-core` and `pinch64-native` | Own guest-machine semantics, canonical state/time, and execution. No toolkit types, windows, host sleeps, or presentation scheduling. |
| Existing `pinch64-host` | Own shared session, launch resolution, storage primitives, pacing/resampling helpers, and renderer access. Reuse it directly from appropriate adapters. |
| Existing `pinch64-rdp` | Own paraLLEl-RDP/Granite integration, CPU scanout, native-image delivery/retention, synchronization, and graphics foreign interfaces. |
| Existing `pinch64-sdl` and narrow desktop helpers | Own concrete controller/audio integration and retained qualified device services. Move accidentally SDL-owned portable application types only where the migration needs them. |
| Headless, libretro, and Android adapters | Keep their existing owners and appropriate host reuse. They do not have to run through the standalone player's worker or lifecycle. |

The crate split preserves an existing Rust/application versus toolkit boundary. Gopher64 demonstrates that optional Cargo features can also keep Slint out of a single-package build; separate crates are an engineering choice for Pinch64, not a Slint requirement. Avoid adding a generic frontend runtime, service bus, plugin ABI, custom Slint platform, or crate per screen.

Use concrete modules and typed Rust values. `pinch64-player` must build and run its service tests without compiling Slint or `slint-build`. Generated Slint types, `ModelRc`, `SharedString`, `Image`, window handles, and display strings do not become durable domain representations or the public player protocol. Keep the public application API small and changeable.

### Thread and state ownership

- The main thread owns Slint components/models and event-loop interaction, native window integration, physical-key translation, focus/modal policy application, and SDL operations that require that thread.
- The session worker owns the active host session, guest execution, guest renderer as currently qualified, progress orchestration, and execution of session requests.
- The audio callback consumes a bounded queue independently of window redraw. Retain the qualified device lifetime and queue behavior.
- Future native GPU presentation may require changes inside the presentation adapter's threading and ownership. Do not assume an arbitrary retained native image is transferable across threads.

Keep one authoritative application model in Rust. Slint owns view state such as selected tabs, scroll, focus, expanded panels, and uncommitted form edits. A click requests work; a worker/application result establishes completion. Display pending, rejected, failed, and completed operations distinctly. Existing session, request, timeline, card, and resource generations invalidate stale actions and results.

Use different delivery policies for different data:

| Data | Contract |
| --- | --- |
| Commands and required completions | Ordered, explicit acceptance/rejection/completion; never silently discard a required operation |
| Application observations | Coherent revisioned snapshots or deltas; coalesce optional UI notification while preserving authoritative results |
| Video frames | One latest-frame slot or equivalently bounded handoff; replace obsolete frames and coalesce wakeups |
| Audio | Ordered bounded queue with explicit underrun, stale-backlog, pause, and timeline-reset policy |
| Telemetry | Sample or coalesce; do not make UI polling a new guest scheduler |

Do not put guest instructions, PCM, or per-frame pixels through a serialized command bus. Reuse existing session/control semantics rather than creating a second UI-only protocol.

## 3. Slint-specific implementation contract

### 3.1 Build, edition, resources, and features

Use external `.slint` files compiled by `slint-build`. Put a `slint-project.json` in the Slint crate root with at least:

```json
{
  "edition": "1.19",
  "main": "ui/app-window.slint"
}
```

Add include/library paths only when used. Make the build, LSP, viewer, and translation extractor consume this project. Configure style/resource embedding through supported build configuration; do not invent unsupported project-file keys. The documented Rust project entry is `slint_build::compile(".")`, or `compile_with_config(".", config)` when applying build settings.

Select a non-Qt widget style explicitly at compile time, initially Fluent for standard controls, with Pinch64's existing theme and custom components layered as appropriate. Do not let a machine's installed Qt change the compiled style. Preserve existing product design rather than adopting another application's appearance.

Set `default-features = false` for Slint. At the audited version, the starting desktop feature set is:

- `std` and `compat-1-18`;
- `backend-winit`;
- `renderer-femtovg-wgpu`;
- `renderer-software` for a deliberate startup/recovery option;
- `accessibility`;
- `raw-window-handle-06` for the public native-dialog parent bridge;
- `unstable-winit-030` for the narrow physical-key/native-event adapter where required.

Confirm exact feature names and target graph when implementing. `compat-1-2` remains an alias, but `compat-1-18` expresses the audited compatibility baseline. Do not enable the default bundle merely for convenience. Keep Slint's Qt backend out of the product graph; the replacement must not regain a Qt dependency through Slint. A second desktop backend, system tray, Skia, an interpreter, or `unstable-wgpu-30` needs a concrete consumer and applicable qualification. Ordinary RGBA images need no native-WGPU import API.

Keep `slint`, `slint-build`, and any internal testing dependency at matching resolved versions. Internal test APIs require an exact `=1.19.1` pin at this baseline and coordinated updates. When relying on a versioned unstable extension, bound it to the audited minor series and review intentional minor upgrades through the normal dependency policy. Commit the root lockfile and use the existing grouped dependency-update policy; version matching is not a permanent dependency freeze.

Embed permitted application UI assets and fonts using the documented desktop-compatible `EmbedFiles` route. Do not use `EmbedForSoftwareRenderer` to enable desktop software fallback: that mode targets software-only embedded use and is not compatible with the planned GPU renderer. Do not bake in a desktop DPI with `with_scale_factor`; use runtime scaling. Preserve licensed font/assets provenance and optional private brand-directory behavior.

### 3.2 Backend selection and failure behavior

For the initial RGBA implementation, let Slint perform automatic backend initialization from the explicit compiled feature set. With only Winit as the production desktop backend, the selected features establish the intended desktop path while allowing documented startup overrides.

**Do not unconditionally call `BackendSelector::select()` or `require_wgpu_30()`.** In audited 1.19.1 source, the explicit selector does not implement the MCP headless backend, while automatic initialization does. An unconditional selector would break the planned headless automation. If a later native customization needs the selector, branch before any UI initialization and preserve the tested headless route.

Support and document `SLINT_BACKEND=winit-software` as a startup diagnostic/recovery selection in a build that includes software rendering. The backend is initialized once; do not promise that a failed or live GPU backend can be replaced in the same initialized process. GPU/surface failures can also arise after initial selection. Report actionable startup errors and qualify the real recovery path.

Keep UI graphics failure separate from guest Vulkan failure. Home, settings, and recoverable guest-renderer error controls must remain usable when guest rendering cannot start. This does not mean a fatal native process crash is recoverable. Same-process workers do not supply Gopher64's child-process fault isolation.

Record compiled features and the actual UI backend/renderer/API and guest renderer independently. A requested renderer string alone is insufficient evidence because some selection paths can fall back. Headless automation must never be reported as native Winit/GPU qualification.

### 3.3 Models, callbacks, identity, and reactivity

Create and mutate components, `ModelRc`, and Slint images on the owning UI thread. Use weak component handles in callbacks and worker notifications to avoid reference cycles. Apply results through supported event-loop handoff. Coalesce notifications before queueing them so a stalled UI cannot accumulate one callback per frame.

Use stable UI models with row-level notifications where useful; do not recreate every model on every service tick. Keep application IDs distinct from row positions. Slint `int` maps to `i32` and `float` to `f32`; do not truncate `u64` session IDs, serials, revisions, timestamps, or counters into those properties. Retain typed IDs in Rust or expose lossless opaque UI keys resolved and validated in Rust. Selection and actions must survive model filtering/reordering without targeting the wrong card or session.

Keep derived presentation declarative. Imperative setters replace bindings, so update source properties/models instead of repeatedly setting computed visibility, geometry, and availability. Slint globals are instantiated per component/window instance; use them for view projection/theme, not as the application's cross-window state authority. Avoid reentrant command execution from property-change handlers.

`spawn_local` runs futures on the UI thread; it does not move blocking work to a worker. Keep emulation, decompression, hashing, storage, and other blocking tasks off that thread. Reuse the existing worker and use async I/O/runtime facilities only where actually needed. Do not introduce `#[tokio::main]` or a second event-loop owner to solve a UI callback problem.

### 3.4 Gameplay keys, focus, modalities, and native dialogs

Slint's logical key events and shortcuts do not distinguish all physical keys, including keypad digits versus the top row. Preserve persisted gameplay/remapping codes through a narrow Winit physical-key translation adapter, reusing the current portable mapping definitions and input-generation contract. Use Slint's text/IME and logical shortcut facilities for forms and application commands. Do not turn text input into guest keypresses.

Register native event hooks only where supported and keep them confined to the frontend. Resolve gameplay, menu, text-editing, native-dialog, and focus-lost contexts before delivering input. Clear held inputs on context transitions and require a fresh activation when the existing policy requires it. Keep controller navigation and SDL event pumping responsive without running a second window or swapchain owner. Unsupported physical-key cases must be explicit rather than silently remapped.

UI `enabled`/visibility properties do not enforce the application input boundary: disabled touch areas may pass input through, and parent focus scopes can receive rejected child events. Gate commands and gameplay input in the Rust context policy as well as in the visible controls. Recovery and modal screens must not accidentally activate the game underneath.

Use `PopupWindow` for genuinely transient content. Its content has a transient lifetime and its default closing behavior is unsuitable as an implicit application-state owner. Use ordinary in-window components for durable pause/settings/recovery flows. `Dialog` layouts do not by themselves define application modality, pause, or input policy.

Use one native file-dialog adapter. Slint's public `WindowHandle` supplies raw handles with `raw-window-handle-06` enabled. Native handles may only become available after show and event-loop processing, particularly on Wayland. Create the dialog when its real owner exists. The ordinary rfd 0.18.0 `set_parent` copies raw handles. Keep the Slint component alive on the UI thread through completion and coordinate closing with that lifetime.

On native Wayland the [temporary rfd integration](../third_party/rfd-0.18.0/PINCH64.md) retains Winit's owned display for a lazy registry shared by the desktop's file, folder and save pickers. Give each dialog its own strong reference to the current window and release it after completion. Refresh globals on the dialog worker before binding another exporter. Keep the registry separate from each short-lived export and leave the window's display connected. Without the exporter, preserve the unparented portal fallback.

For changes to this path, count both registry requests and live server resources on one player across repeated accept and cancel visits. Match each export to the portal parent and import. Verify the response, explicit revocation and import invalidation before the next export. Exercise close during a dialog, absent and returning globals, and an unavailable service. See [#2275](https://github.com/boburning/pinch64/issues/2275) for the comparison route.

Qualify Open/save/folder dialogs on the claimed desktop configurations: real ownership, responsiveness, cancellation, returned paths, focus restoration, held-input release, and obsolete-result rejection. Preserve the selected Linux portal/backend prerequisites. A simulated picker is suitable for many workflow tests but is not evidence for native dialog behavior. Do not create a dummy SDL window or build a custom file browser as a shortcut.

### 3.5 Frame presentation and audio

Keep RGBA conversion in the presentation adapter. Validate dimensions, checked allocation size, byte length, stride, channel order, and alpha convention before creating a Slint pixel buffer. The public `clone_from_slice` route copies; do not describe it as ownership transfer or zero-copy. Convert only a new frame revision and keep memory bounded.

Represent intended display aperture separately from raw pixel dimensions. The current Qt view fits a 4:3 rectangle and uses linear filtering. Initially reproduce that behavior explicitly: fit the aperture in the available space, place the field/frame image in that rectangle with the intended stretch, and select filtering deliberately. Slint's context-dependent default image fit must not decide N64 field geometry. Preserve any later user-facing filtering choice under its existing owner.

Keep session/timeline/frame/resource identity sufficient to reject obsolete images after restart, restore, end, or renderer replacement. Surface resize/minimize/fullscreen is not an instruction to reset the guest or create a new save writer. Keep the existing native image/retention path available for other frontends and future measured optimization; do not narrow the host API to CPU frames.

Do not add native Vulkan/WGPU image sharing by default in this cutover. The documented WGPU path needs a shared compatible device/queue, supported formats/usages, synchronization, and ownership; arbitrary Granite `VkImage` handles are not accepted automatically. If the initial presentation cost is unacceptable for the intended workload, investigate a concrete adapter before final acceptance, rather than silently accepting the regression or designing unused general backends.

Retain audio queue, resampling, drift, device recovery, pause, fast-forward, and restore behavior. UI timers may service desktop I/O, but do not drive guest time or define audio delivery. Avoid permanent animation ticks and unneeded redraw polling while idle. Slint's `AfterRendering` occurs before presentation; label measurement stages accurately and do not call that timestamp visible/display latency.

### 3.6 Text, accessibility, layout, and visual compatibility

Use edition 1.19's layout semantics deliberately, including conditional/repeated content sizing. Test compact windows, long translated strings, font scaling, DPI changes, and variable-height rows. Use virtualized list controls where the existing data set warrants them; preserve stable selection identity.

Keep the established colors, typography roles, visible focus, contrast modes, and responsive layout. Reuse standard control semantics when practical. Custom controls need appropriate accessible roles, labels, values, actions, and keyboard behavior. Basic accessible operation already delivered remains in scope; broader unfinished accessibility work does not become a new cutover gate.

Use the documented translation extraction/bundled `.po` route where suitable; do not introduce a runtime gettext dependency unless needed. Preserve plural forms and explicit localization of Rust-originated statuses/errors. Correct shaping or translated text alone does not establish complete RTL layout behavior; retain the existing pseudo-locale checks and inspect the real layout.

Keep the software-startup UI functional with a conservative visual vocabulary. Some transforms and effects differ across renderers, and blur/shadow features can require Skia or extra redraw work. Do not make optional decoration a reason to add Skia or a custom renderer. Use explicit supported wrapping, clipping, alpha, and image behavior in shared screens.

### 3.7 Close, cancellation, and shutdown

Intercept window-close requests. Keep the window shown while the authoritative application resolves save/progress decisions and completes required work. Do not equate `hide()`, a closed popup, or a dropped UI handle with a completed session shutdown.

On accepted close: stop accepting new work, invalidate stale dialog/input/frame deliveries, complete required persistence under the existing progress policy, stop/join owned worker/device services in a deadlock-free order, release UI/presentation resources, and end the event loop. Make teardown idempotent for early initialization failure and ordinary close. If the worker must finish after the event loop exits, its completion and join must not depend on a queued UI callback.

`quit_event_loop` does not guarantee that previously queued events will run. Never enqueue a required final save/result delivery and immediately quit assuming it will execute. Use authoritative completion/join state; weak UI delivery is an optional observation once its owner disappears.

## 4. Existing behavior to carry across

Inventory the Rust methods and Qt adapters before deleting them. The `Action` enum alone misses settings, mapping, calibration, diagnostics, and other entry points. Use `frontend/qt/player.h`, `player.cpp`, `main.cpp`, `keyboard.cpp`, QML callbacks, the player guide, and workflow tests together.

| Area | Required replacement behavior |
| --- | --- |
| Launch and identity | `pinch64` executable, app namespace, useful help/exit results, positional game, arbitrary working directory, explicit `--profile`, optional private `--brand-dir` |
| Default profile | Preserve actual Windows/Linux profile paths and discovery of saves, mappings, hardware settings, and Paks. Measure the current QStandardPaths result; do not guess from a generic directory helper. |
| Open | Native picker, copy-only drop, raw images/ZIP, direct single-member open, explicit multiple-member choice, cancel/retry, unreadable-content feedback |
| Playback | Integrated image and overlays, Play/Pause/Resume, Restart, End, fullscreen, resize, picture/audio unavailable states, renderer retry |
| Input context | Keyboard and controller navigation, visible focus, held-key/button release, fresh activation, no menu/text/dialog input leaking into gameplay |
| Controller setup | Existing four-port assignment, reconnect/identical-device handling, remapping, stick calibration/deadzone, rumble, disconnect behavior |
| Hardware | Auto/manual memory and port/Pak choices, effective settings and reasons, per-game overrides, inheritance/default reset |
| Paks | Create/import/bind/swap, shared/game-specific ownership, notes/free space, locks/conflict behavior |
| Ordinary progress | Save/End/cold return, histories, live/disk conflict refusal, retry, safe copies, copy-and-end, recovery selection, displaced progress, existing clock semantics |
| Save interchange | Imports and Mupen64Plus/Project64/RetroArch exports, including exact names, case, bytes, and port mapping |
| Temporary state | Existing capture/load actions and their interaction with durable progress/card compatibility |
| Diagnostics | Deliberate report export, correct UI and guest renderer/engine facts, audio/pacing observations, existing privacy defaults |
| Text and access | Accessible labels/actions, keyboard order, scaling, contrast palettes, long-string/RTL pseudo-locale behavior, plural forms |

Move C++-owned application behavior to the correct Rust owner: startup/profile resolution, portable key conversion, report/export formatting, secure card identifiers, and result interpretation. Do not reduce the migration to repainting the existing Rust `Action` enum.

The shipping build currently selects the reference CPU with native RSP enabled. Keep that release configuration; native CPU remains an explicit opt-in configuration. Do not use `--all-features` as the new release recipe or change emulation defaults during a toolkit migration.

## 5. Work packages and execution order

### W0 — Establish the implementation baseline

**Owner:** integration lead. **Dependency:** none.

- Start from fresh main in an isolated integration branch/worktree. Read current AGENTS and delivery instructions; check #370 and active frontend work to avoid overlapping edits.
- Record the baseline, release feature set, current profile locations, and observable behavior inventory above. The review found no open Slint PR at its lookup; recheck before implementation.
- Revalidate Slint/current toolchain/features and dependency policy. Historical Slint advisory/license findings are inputs, not current results. Resolve the actual graph or record a narrow policy-compliant disposition; do not blanket-ignore advisories or disable accessibility to hide them.
- Agree on the small player request/observation/frame contract and file ownership for parallel lanes. Reuse existing public control semantics where applicable.

**Done:** the concrete contract, current source inventory, dependency selection, and feature/profile requirements are recorded with the implementation. No new architecture study or migration platform is required.

### W1 — Extract the typed player library and create the Slint build

**Owner:** runtime/integration lead. **Dependency:** W0.

- Rename/refactor `pinch64-qt` into `pinch64-player`; retain player/progress/audio implementation and meaningful tests.
- Replace the unsafe application C ABI, numeric transport encodings, callback contexts, and borrowed `View` pointers with safe typed Rust operations and owned/lifetime-correct observations.
- Add `pinch64-slint`, its `pinch64` binary, compiled `.slint` entry point, project file, explicit style/resources/features, and minimal startup shell.
- Keep core/headless/libretro and service-only builds independent of Slint. Preserve SDL's required main-thread operations; do not move its event pump to an arbitrary worker to make the crate diagram look cleaner.
- Establish weak/coalesced UI notification, coherent application observations, stable identities, and close/teardown ownership.

**Done:** existing service tests pass without Slint; the real Slint shell builds under the intended release feature graph; the two crates have a small concrete API that other lanes can use.

### W2 — Prove the real integrated player first

**Owner:** frontend/runtime integration pair. **Dependency:** W1.

- Present an actual authored fixture or authorized game's frames with correct colors, 4:3 aperture, filtering, bounded delivery, and a Slint pause overlay.
- Connect retained audio/controller services, physical keyboard translation, focus/modal context, resize, fullscreen, minimize, and return to Home.
- Complete Open → Play → Pause → Resume → End → reopen through the real interface. Include cancellation and stale-result handling.
- Exercise a real parented native picker on each claimed desktop configuration and missing guest-renderer feedback.
- Exercise software UI startup separately and confirm that default production startup and headless automation both remain reachable.
- Attribute presentation cost using existing instrumentation: guest work, scanout/readback, UI conversion/upload, render/presentation stages. Do not add a broad benchmark campaign.

**Done:** real integrated behavior is demonstrated before the full screen inventory is ported. Service calls or a Slint launcher that starts the old SDL/Qt player do not satisfy this package.

### W3 — Port remaining workflows and application glue

**Owner:** UI/workflow lane. **Dependency:** W1 data contract and W2 input/modal contract.

- Implement every currently working behavior in the matrix in section 4, including controller/Pak and hardware setup, ordinary progress/history/recovery, all save interchange routes, temporary state, and diagnostics.
- Move retained C++ product behavior to Rust and keep completion/failure/pending state authoritative.
- Port the existing visual design into a small set of components/tokens. Use explicit bindings, stable models, accessibility semantics, localization, and responsive layouts.
- Avoid an unrelated visual redesign, catalog expansion, new achievements/mods/cheats functionality, and broad accessibility work beyond retained behavior.
- Maintain a behavior-to-implementation-to-evidence checklist. No inert controls or silent feature deletions.

**Done:** all current product routes work through Slint and their observable effects are verified. Unimplemented roadmap work retains its original status.

### W4 — Replace UI test drivers and establish runner workflows

**Owner:** test/integration lane, alongside W1–W3.

Use the three complementary levels below. All reuse the production callbacks/services; test hooks must not bypass the route being verified.

| Level | Use | Limit |
| --- | --- | --- |
| Player service tests | Command lifecycle, persistence, generation invalidation, audio queues, independent expectations | Does not establish UI routing or rendering |
| Free semantic/headless Slint automation | Real controls/callbacks, application state, layout, screenshots, compact/text/focus scenarios | Does not establish OS-native input, native dialogs, physical audio, or GPU presentation |
| Native packaged Windows/Linux journeys | Actual startup/backend, window events, picker ownership, physical-key path, presentation and recorded audio/device scope | Does not automatically qualify every driver, controller, compositor, or future platform |

The default internal testing backend renders no pixels and uses fixed text metrics. Its exact-version APIs can support a small isolated semantic harness. Event-loop initialization is once per process; organize integration tests as independent processes/binaries or one orchestrated event-loop test rather than repeatedly initializing global state in parallel tests.

For the shipped crate, W4's headless inspection needs
`--features player,slint/mcp --bin pinch64`. See the
[current development commands](TESTING.md#inspect-the-slint-player)
for compile-time metadata, loopback access, live preview and limits.

The headless route is an unstable automation feature. It still needs the application to show its Slint window and run the event loop; it does not provide a native OS window. Inject picker/device services where needed and tolerate absent native handles/Winit hooks, while routing controls through the actual application commands. Keep injected services confined to test/automation wiring.

Enable `slint/mcp` and `slint/live-preview` only with development command-line features, as upstream recommends. Do not add them to the application's default or named release features. Keep production dependency/features and automation builds distinct; verify release artifacts do not include the server. The paid GUI Test Framework is not a dependency of this plan.

Prefer accessible labels/actions, stable element identification, and existing public application observations. Experimental `@testable` can expose scalar properties if a concrete test needs it, but is not a prerequisite for the migration; do not base the production architecture on experimental language features. A preview of isolated `.slint` source is useful for design, not proof of runtime callbacks, persistence, or native integration.

Port the meaningful Qt workflow assertions, not every QtTest line. Preserve independently expected progress bytes and outcomes, mismatch/conflict negatives, recovery choices, renderer/audio failures, compact dialogs, text/plurals/contrast, and the exact enumerated filenames/case/bytes of all three export formats. Ensure the suite runs a nonzero expected inventory; an empty feature-disabled pass is a failure of qualification.

**Done:** service, real UI semantic/screenshot, and scoped native evidence cover the current behaviors. The repeatable runner guide works without a paid testing product or mandatory external service.

### W5 — Replace packaging, CI, source delivery, and current guides

**Owner:** packaging/CI lane. **Dependency:** W1 executable/features; proceed in parallel with W2–W4.

| Existing location | Required action |
| --- | --- |
| Root `Cargo.toml` / `Cargo.lock` | Replace old player member with player and Slint crates; audit production and test feature graphs |
| `frontend/qt/CMakeLists.txt`, native frontend sources | Retire Qt application build/deployment after replacement is integrated |
| `tools/package/qt.py`, `check_qt.py`, tests | Replace with toolkit-neutral `player.py` / `check_player.py` and meaningful package checks |
| `tools/package/release.py` | Update candidate schema, player names, notes, source closure, assembly mapping and expected assets |
| `tools/package/libretro.py` | Update shared `SOURCE.md` and source-archive player instructions without breaking libretro packaging |
| `qt-player.yml`, `windows-qt.yml` | Replace with Windows/Linux player workflows; remove Qt SDK/plugin/source acquisition |
| `ci.yml` | Preserve service checks and explicitly compile/test generated Slint UI for frontend changes |
| `release.yml` | Update workflow/artifact references and counts; remove new-release Qt-source staging |
| Package `PLAYER.md`, manifests/notices | Document actual launch, profile, UI/guest backend, platform libraries, features, source and licenses |
| Website/release generation and tests | Update current player artifact/link expectations; retain historical source-release recognition |
| Repository-owned skills and discovery | Retire active QML-specific guidance, update session/performance commands and focused Slint instructions using existing provenance/maintenance machinery |

Preserve current Windows ZIP and Linux archive delivery. AppImage/update-channel work remains with its existing owner unless already landed on fresh main. Slint's MSIX and Flatpak examples are options, not migration requirements. Do not add store accounts, signing charges, hosting, subscriptions, or recurring CI spend.

Package all required permitted resources and native/runtime dependencies. Test extraction and launch from an arbitrary working directory on a machine without a Qt SDK or checkout. Removing Qt does not remove the renderer's C/C++ build, SDL, or all CMake usage. On Windows, exercise the real MSVC debug and release paths; use the documented stack-size remedy only if the generated/debug build needs it.

Use Slint's GPLv3 option under Pinch64's existing GPL-compatible project policy. Record actual selected license expressions and third-party notices; preserve upstream license text rather than mechanically converting GPL-only components to GPL-or-later. Verify corresponding-source closure and a rebuild using the shipped feature set. Previously published Qt/ICU source artifacts remain available for old releases.

Keep CI proportional: use current hosted capacity, relevant path selection, existing caches, and existing Required contract. Replace old jobs rather than maintaining parallel toolkit pipelines. Keep expensive full-source/reproducibility checks at their existing appropriate release scope. Test the integrated final revision, then rerun only affected checks after changes or concrete failures.

**Done:** extracted Windows/Linux candidates launch without Qt; all resources, source, notices, release assembly, docs, and current links match the actual Slint product.

### W6 — Final integration and single cutover

**Owner:** integration lead, then a fresh independent non-writing reviewer. **Dependency:** W1–W5 complete.

- Delete the active Qt frontend, obsolete C ABI/header, QtTest driver, Qt-only build/deployment logic, and toolkit-specific runtime workarounds.
- Update D13, `FRONTEND.md`, `ARCHITECTURE.md`, implementation/product roadmaps, development/testing/dependency/agent guides, package instructions, website generation, and skill discovery as applicable.
- Preserve historical audits, published evidence, and old source obligations. Add a supersession note where readers need current direction; do not rewrite historical observations.
- Have the independent reviewer assess the integrated diff, requirements coverage, lifecycle/input/persistence boundaries, dependency graph, packaging, and the credibility of the evidence. Fix findings and reassess the changed final head.
- Complete Required and relevant player checks, guarded squash merge under the repository's existing authorization and rules, and post-merge verification. Follow the existing preview-release policy; no separate rollout program is introduced.
- Report delivered commit/artifacts, tested hosts/backends/engine modes, remaining limitations, and any genuine blockers. Do not claim main, a package, a release, or hardware verification that was not completed.

**Done:** main has one maintained Slint desktop product, new builds/releases/current instructions use it, and Qt is absent from the active product dependency/runtime/package graph. Historical textual occurrences of Qt are legitimate.

## 6. Final acceptance matrix

| ID | Required outcome and evidence |
| --- | --- |
| A01 | `pinch64-player` service build/tests exclude Slint and slint-build; core/headless/libretro retain independent dependency scope. |
| A02 | Matching Slint/tooling/testing versions, explicit edition/style, selected production/test graphs, dependency policy and licenses are recorded. |
| A03 | Production defaults remain reference CPU/native RSP; native CPU is opt-in and diagnostics report the actual mode. |
| A04 | Default and explicit profiles on Windows/Linux find existing progress/settings/Paks without relocation or accidental new namespaces. |
| A05 | Actual Slint Open → Play → Pause → Resume → End → cold reopen succeeds, followed by a new action using restored progress. |
| A06 | Raw/ZIP/multi-member/CLI/drop/native-dialog cancellation and errors use correct operations and preserve intended state. |
| A07 | Physical gameplay/remap keys preserve identifiers, including keypad distinctions; text/IME/shortcuts remain correct and separate. |
| A08 | Keyboard/controller focus/modal transitions clear held input, reject stale activation/results, and prevent input leaking through overlays. |
| A09 | Implemented assignment/remapping/calibration/reconnect/rumble and hardware/Pak choices retain their behavior. |
| A10 | Progress conflicts, recovery/copies/end, histories, temporary states, and clock semantics have actual effect and completion evidence. |
| A11 | All three save-export routes pass independent exact filename/case/byte/port expectations; applicable import/mismatch negatives remain. |
| A12 | Correct frame colors/alpha/aperture/filtering, bounded latest-frame delivery, no stale frame after session/timeline changes, resize/fullscreen/minimize behavior. |
| A13 | Guest-renderer failure remains explainable through the UI; software UI startup and native default are independently exercised and identified. |
| A14 | Audio service/queue behavior remains independent of redraw; tested device/virtual/physical observation scope is explicitly recorded. |
| A15 | Close waits for required completion, cancellation is coherent, no shutdown depends on callbacks after quit, no live worker/dialog/server leaks. |
| A16 | Accessible real controls, keyboard focus, compact/scaled/DPI layouts, contrast, long/RTL pseudo-locale text and plurals retain current scope. |
| A17 | Nonzero meaningful semantic tests and real headless screenshots; evidence distinguishes no-pixel testing, software-headless, and native rendering. |
| A18 | Extracted native Windows/Linux packages work without Qt/checkout; actual native picker and claimed window/input paths are verified. |
| A19 | Corresponding source/notices, release metadata/assembly, website links, and current commands match the shipped feature/resource graph. |
| A20 | Active Qt implementation/pipeline retired; independent review, Required/relevant checks, guarded integration, and post-main evidence completed. |

Evidence must identify commit, host, UI backend/renderer/API, guest renderer, engine configuration, input source, and audio observation method where relevant. A renderer callback is not a physical-display timestamp. A headless screenshot is not Windows/Wayland/native-dialog qualification. If native Wayland is claimed, exercise its handle/focus/dialog path; otherwise retain the actual Linux scope explicitly.

Do not add full-speed Mario/Kart/Zelda gates, every physical controller or screen reader, Android, macOS, or unrelated future features to this frontend substitution. Existing beta/performance/device gates retain their scope and status. Finish all independently possible work if one required platform result is blocked; report that result as blocked rather than substituting different evidence.

## 7. Parallel lanes and continuity

| Lane | Owns | Coordination |
| --- | --- | --- |
| Runtime/integration | Player library, contract, lifetime, manifests, final branch | Establish W1 interfaces; integrate bounded changes |
| Slint workflows/testing | Components, adapter, input/modal routes, real UI tests | Consume agreed types; coordinate contract changes |
| Packaging/CI/docs | Packages, release wiring, current guides/skills | Consume agreed binary/features/resources |
| Independent review | Non-writing assessment of complete integrated result | Fresh reviewer after writing; no competing implementation ownership |

Use isolated worktrees for concurrent writers and repository-owned instructions shared across local/cloud Codex and Claude runners. Store concise implementation checkpoints: current head, completed packages, outstanding acceptance IDs, commands/results, and next action. Resume from evidence rather than repeating the audit. Retire disposable build outputs/worktrees through the existing cleanup procedure.

The critical path is **typed player contract → integrated gameplay/input/modal slice → complete existing workflows → final packages/review/cutover**. Tests develop alongside the relevant behavior; packaging proceeds in parallel. Track completion by accepted outputs rather than calendar estimates or lines ported.

## 8. Roadmap reconciliation and deliberate deferrals

| Existing owner | Migration treatment |
| --- | --- |
| M4-09 / #370 | Main migration checklist and retained standalone journey; the Slint decision and stop-Qt direction are already authoritative |
| M5-05 / #41 | Slint packages/source/notices and delivered-player scope |
| M4-05 / #12 | Later shared Rust/Slint integration; retain Android diagnostics and native platform acceptance |
| #35 / #36 | Retain input/progress ownership and completed services; attach replacement-adapter evidence |
| #10 / #11 / #15 | Existing performance/audio owners receive attributable integration findings |
| #454 | Same production command/observation contracts; replace toolkit automation only |
| #423 | Preserve basic implemented access/localization; broader scope remains tracked |
| #1520 and later enhancements | Consume the new frontend as backend capability becomes available; no new cutover feature scope |

Recheck issue identities/status against fresh main; this table is a routing map, not a duplicate roadmap or a claim all those issues are open.

### Future roadmap work

All future standalone UI work in the existing roadmap targets `pinch64-slint`
and the shared `pinch64-player` services. This includes later milestone tasks
that say only "player", "frontend", or "UI", and the intended capabilities in
older Qt/QML recommendations. Existing issue owners, priorities, dependencies,
and acceptance remain authoritative. Later features do not become W0–W6
prerequisites. Shared core/host services, headless tools, libretro integration,
SDL diagnostics, and the existing Kotlin diagnostics retain their independent
owners and can advance without waiting for the Slint UI.

| Future work and existing owners | Slint treatment |
| --- | --- |
| Standalone journey and announcement: #370, #1264 | Qualify the delivered Slint player from #41; old Qt package pins and results are historical evidence. |
| Hardware defaults, controllers, accessories and progress: #34, #35, #36 | Keep shared behavior and persistence contracts; implement new controls and replacement-adapter evidence through Slint. |
| Performance, audio and automatic quality: #10, #11, #15, #1520 | Attribute Slint frame conversion/upload, UI scheduling and delivered-package costs separately from guest work. Preserve the later automatic-quality stage and independent core/SDL/libretro measurements. |
| Packages, updates, launchers and later platforms: #41, #424, #12 | Target the Slint bundle and portable launch contracts. Preserve existing channel/AppImage choices, native Android work, and separate platform qualification. |
| Library, artwork and verified patches: #419 | Use Slint views over shared local catalog, artwork and launch services. |
| Enhancements and cheats: #499 | Put new player controls in Slint over shared capability/operation contracts; core and libretro remain toolkit-independent. |
| Presentation, visual enhancements and capture: #420 | Use the Slint presentation adapter and shared renderer/capture services. Qualify the actual replacement filter/composition path. |
| Movies, replays and developer workflows: #421, #422 | Use Slint for optional standalone controls, overlays and editors; deterministic records, verification and developer tools remain independent. |
| Accessibility and localization: #423 | Preserve current basic behavior and carry future controls, semantics, translations and platform evidence into Slint. Historical Qt-only upstream bug work is not a Slint defect or a new acceptance requirement. |
| RetroAchievements: #973 | Preserve the libretro-first sequence; the later standalone controls and presentation use Slint. |
| Multiplayer and communications: #411–#414 | Keep simulation, protocols and session services independent; future standalone room, invite, status and recovery UI uses Slint. |
| Peripheral/media workflows: existing [M6 hardware owners](PERIPHERALS.md) | Keep device behavior and evidence independent; any new standalone selector, settings or error surface uses Slint through the existing input/progress owners. |
| Optional native-session delivery: #4 | Preserve runtime/content/progress qualification; any later standalone selection or status surface belongs to the Slint player. |
| Runner and UI automation: #641, #370 | Extend the session/semantic contracts to the actual Slint adapter. QML tools remain for frozen-baseline reproduction and retirement only. |

Retire Qt-specific chores that have no remaining product purpose: application
C ABI generation, CXX-Qt adoption, Qt SDK/deployment expansion, and new Qt-only
profiling, test or UI campaigns. Preserve the underlying behavior or measurement
goal where it is still needed, and implement it with Slint or an appropriate
shared Rust/native service under its existing owner. Do not recreate a Qt-only
tool merely under a new name. Existing Qt commands, source obligations and
recorded measurements keep their actual baseline scope until W5/W6 replaces
the relevant consumer. New acceptance must identify the Slint implementation
and package actually exercised.

The website follows the shared Pinch64 brand and product requirements; it does
not acquire a dependency on either desktop toolkit. Dated audits and old issue
comments preserve their original evidence, but their future Qt directions are
superseded by this mapping and D13.

Defer native GPU image sharing unless needed to meet the actual integration budget; custom Slint backends/renderers; general UI plugins/dynamic component loading; a second SDL gameplay product; store packaging/updaters not already selected by their owners; unrelated visual redesign; optional new emulator features; and full mobile/macOS delivery.

For later Android work, current Slint documentation specifies a NativeActivity-based integration, API 26+, and NDK r30+ for prebuilt Skia. Keep existing Gradle/cargo-ndk ownership where suitable; document-storage grants, activity/surface/process lifetime, audio, touch, and durable recovery remain platform work. Desktop Winit success does not qualify Android. Gopher64's separate Slint/SDL activities are useful evidence for explicit platform ownership, not a requirement to reproduce that topology.

## 9. Source index

Sources were read on December 18, 2026. Prefer the tagged source when a current prose overview conflicts with the actual versioned API. The sections above record the consequential API/source corrections and their implementation obligations.

### Pinch64 and comparison

- [Pinch64 application ownership](https://github.com/boburning/pinch64/blob/341e816202368597363320a095cc2a00ef580b11/docs/ARCHITECTURE.md#standalone-ui-and-presentation)
- [Current frontend](https://github.com/boburning/pinch64/blob/341e816202368597363320a095cc2a00ef580b11/docs/FRONTEND.md)
- [Rust player source](https://github.com/boburning/pinch64/tree/341e816202368597363320a095cc2a00ef580b11/crates/pinch64-qt/src)
- [Qt application source and workflows](https://github.com/boburning/pinch64/tree/341e816202368597363320a095cc2a00ef580b11/frontend/qt)
- [Host native-image delivery](https://github.com/boburning/pinch64/blob/341e816202368597363320a095cc2a00ef580b11/crates/pinch64-host/src/cartridge.rs#L1912-L1948)
- [Packaging and source helpers](https://github.com/boburning/pinch64/tree/341e816202368597363320a095cc2a00ef580b11/tools/package)
- [Gopher64 launcher](https://github.com/gopher64/gopher64/blob/511f261f3a014eafb59db77e623594d0b4d12bab/src/ui/gui.rs#L619-L692), [native presentation](https://github.com/gopher64/gopher64/blob/511f261f3a014eafb59db77e623594d0b4d12bab/parallel-rdp/interface.cpp#L754-L870), and [optional GUI dependencies](https://github.com/gopher64/gopher64/blob/511f261f3a014eafb59db77e623594d0b4d12bab/Cargo.toml)

### Slint primary sources

- [Release 1.19.1](https://github.com/slint-ui/slint/releases/tag/v1.19.1) and [tagged changelog](https://github.com/slint-ui/slint/blob/v1.19.1/CHANGELOG.md)
- [Documentation overview](https://docs.slint.dev/latest/docs/slint/), [Rust integration](https://docs.slint.dev/latest/docs/rust/slint/), and [public API contract](https://github.com/slint-ui/slint/blob/v1.19.1/docs/development/public-api.md)
- [Project file](https://docs.slint.dev/latest/docs/slint/guide/tooling/project-file/), [editions](https://docs.slint.dev/latest/docs/slint/guide/language/concepts/editions/), and [build configuration](https://docs.slint.dev/latest/docs/rust/slint_build/struct.CompilerConfiguration)
- [Cargo features](https://docs.slint.dev/latest/docs/rust/slint/docs/cargo_features/) and [actual manifest](https://github.com/slint-ui/slint/blob/v1.19.1/api/rs/slint/Cargo.toml)
- [Winit backend](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/), [automatic selector](https://github.com/slint-ui/slint/blob/v1.19.1/internal/backends/selector/lib.rs), and [explicit selector](https://github.com/slint-ui/slint/blob/v1.19.1/internal/backends/selector/api.rs)
- [Image](https://docs.slint.dev/latest/docs/rust/slint/struct.Image), [SharedPixelBuffer](https://docs.slint.dev/latest/docs/rust/slint/struct.SharedPixelBuffer), [WGPU integration](https://docs.slint.dev/latest/docs/rust/slint/wgpu_30/), and [RenderingState](https://docs.slint.dev/latest/docs/rust/slint/enum.RenderingState)
- [Weak handles](https://docs.slint.dev/latest/docs/rust/slint/struct.Weak), [models](https://docs.slint.dev/latest/docs/rust/slint/trait.Model), [spawn_local](https://docs.slint.dev/latest/docs/rust/slint/fn.spawn_local), and [quit_event_loop](https://docs.slint.dev/latest/docs/rust/slint/fn.quit_event_loop)
- [Keyboard input](https://docs.slint.dev/latest/docs/slint/reference/keyboard-input/overview/), [focus](https://docs.slint.dev/latest/docs/slint/guide/development/focus/), [WindowHandle](https://docs.slint.dev/latest/docs/rust/slint/struct.WindowHandle), and [Winit integration](https://docs.slint.dev/latest/docs/rust/slint/winit_030/)
- [Custom controls](https://docs.slint.dev/latest/docs/slint/guide/development/custom-controls/), [widget styles](https://docs.slint.dev/latest/docs/slint/reference/std-widgets/style/), [translations](https://docs.slint.dev/latest/docs/slint/guide/development/translations/), and [fonts](https://docs.slint.dev/latest/docs/slint/guide/development/fonts/)
- [Testing backend and headless MCP](https://github.com/slint-ui/slint/blob/v1.19.1/internal/backends/testing/README.md), [MCP implementation guide](https://github.com/slint-ui/slint/blob/v1.19.1/docs/development/mcp-server.md), [live preview](https://docs.slint.dev/latest/docs/slint/guide/tooling/live-preview/), and [UI Testing guide](https://docs.slint.dev/latest/docs/slint/guide/development/ui-testing/)
- [Packaging](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/packaging/general/), [Android](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android/), [license selection](https://github.com/slint-ui/slint/blob/v1.19.1/LICENSE.md), and [rfd](https://docs.rs/rfd/latest/rfd/)
