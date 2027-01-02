# Emulation enhancements

D28 approves this staged roadmap following the December 9, 2026 enhancement
review. These are planned capabilities and qualification requirements; the
owning issues and Project #3 track delivery. A renderer option, research result
or prototype does not establish shipped support.

Preserve the ordinary offline Open/Play workflow, original content and player
progress. D07–D09 retain paraLLEl-RDP as the initial renderer. D22 remains the
single automatic-quality policy. The initial beta renders at fixed native 1×
by default without Auto ([D32](DECISIONS.md#d32-delivery-boundaries)) and keeps its
existing presentation, pacing, input and progress gates; this plan adds no mandatory
enhancement, resolution floor, alternate renderer or new device qualification.

## Delivery map

Dependencies mean the accepted behavior consumed by the slice. Independent
work can proceed without closing every parent or qualifying every future host.

| Capability | Owner and stage | First deliverable |
| --- | --- | --- |
| Correct output geometry and a game's active native widescreen mode | Existing M3-05, M4-04 and M4-09 presentation scope | Preserve the active display aspect and aperture within the declared scope, recover from display changes, and give intelligible guidance where the game owns its mode. |
| Higher internal resolution and Auto quality | [M3-04 / #8](https://github.com/boburning/pinch64/issues/8), [M3-05 / #9](https://github.com/boburning/pinch64/issues/9), [M4-08 / #14](https://github.com/boburning/pinch64/issues/14) for the fixed setting, [M6-27 / #1520](https://github.com/boburning/pinch64/issues/1520) for Auto | Native plus qualified backend-supported scales, manual intent and effective settings; under D32, fixed or launch-only selection is valid before live transitions qualify. Further work follows live priorities, explicit pauses and adoption authority, without waiting for a beta designation. The Slint player has a 2× launch choice, off by default, for every game or one ([player](../crates/pinch64-slint/README.md)). |
| Output scaling, aspect preferences, crop and stretch | [M6-20 / #420](https://github.com/boburning/pinch64/issues/420), early optional slice | Aspect-preserving fit and integer sizing, explicit crop/stretch, per-game override and reset, with tested mode/scene changes. The Slint player has fit (default), whole-multiple and stretched sizes, an even crop of 2% to 8% at every edge, smooth or sharp sampling, television lines and softer flashing (both off by default), for every game or one ([player](../crates/pinch64-slint/README.md)). |
| AA, filtering, VI appearance and downsampling | M6-20 with M4-09, using applicable M3 evidence | Start [clarity comparisons](TESTING.md#image-clarity-comparisons) at 1×. Offer a proven option with measured cost and an immediate or clearly explained restart-based return. |
| Shader/CRT presets and capture | M6-20 early optional slices | One qualified existing preset workflow and one player-facing screenshot/capture path; distinguish raw game output from the composed image. |
| HD texture replacement | M6-20 later independent slice | One documented pack-format/revision scope with import, enable/disable, removal, bounded loading and memory, and original-texture fallback. |
| True widescreen and ultrawide game modifications | [M6-25 / #499](https://github.com/boburning/pinch64/issues/499) | A revision-qualified wider-view pilot with HUD, culling, menus, cutscenes and applicable splitscreen evidence. The Slint player has a [Wider 3D view](../crates/pinch64-slint/README.md#wider-3d-view) for each game, off by default, without evidence for particular games. |
| Game FPS patches and guest-changing control patches | M6-25, independently qualified families | Exact-revision recipes with actual game-behavior, input/audio, progress and restore evidence. |
| Player-facing cheats | M6-25, scoped mechanism pilot | A documented supported code subset and revision association, explicit activation/removal semantics and controlled state/replay interactions. |
| Fast-forward and slow motion | [M4-04 / #11](https://github.com/boburning/pinch64/issues/11) and [M4-09 / #370](https://github.com/boburning/pinch64/issues/370), later optional slices | Deliberate host speed controls with hold/toggle/reset, clear effective speed and an explicit audio policy. Their addition does not gate M4 or beta. The Slint player has fast-forward (Tab hold, Shift+Tab toggle, Back with the right trigger) with optional pitch-preserving sound (muted by default), measured speed and a pause-menu limit (unlimited by default), and muted slow motion at a chosen 25–75% speed (F8 hold, Shift+F8 toggle, Back with the left trigger), with both keys rebindable in the Keyboard panel and both pad shortcuts in the Gamepads panel ([player](../crates/pinch64-player/README.md#fast-forward-and-slow-motion)). |
| Controller conveniences | [M4-02 / #35](https://github.com/boburning/pinch64/issues/35); deeper access in [M6-23 / #423](https://github.com/boburning/pinch64/issues/423) | Existing modern-pad/keyboard defaults, all C-buttons, stick range/deadzones, remapping, rumble, per-port ownership and reconnect; evaluate additional aiming mappings separately. |
| Save states and resume | [M4-03 / #36](https://github.com/boburning/pinch64/issues/36), presented by M4-09 | Existing safe state/save actions and compatible continuation; optional history, thumbnails or automatic resume follow their own storage and recovery evidence. |
| Rewind and run-ahead | [M4-07 / #37](https://github.com/boburning/pinch64/issues/37), rewind adopted, run-ahead a conditional experiment | Adopt, narrow, defer or reject after actual renderer-backed restore, side-effect containment and useful recovery/latency results. |
| Frame advance and input movies | [M6-21 / #421](https://github.com/boburning/pinch64/issues/421) | Explicit guest-boundary stepping and deterministic replay with first divergence and isolated effects. |
| Frame interpolation, HDR and VRR-specific claims | M6-20 later independent evaluations | A bounded experiment for the actual renderer/display path; report visual, pacing, latency and resource results before adoption. |

M6-19 owns the [verified patch workflow](https://github.com/boburning/pinch64/issues/419)
used by M6-25. Its patch slice can ship independently of the optional library.
Headless runs apply exact-base BPS patches in order
([exact-base patches](TESTING.md#exact-base-patches)), and the Slint player
plays a game with one
([play a game with a patch](../crates/pinch64-slint/README.md#play-a-game-with-a-patch)).
M4-06 owns the [libretro integration](https://github.com/boburning/pinch64/issues/13):
frontend shaders, output scaling, speed controls and save ownership stay with
the frontend. Core-owned enhancements still require explicit capability and
geometry negotiation. Standalone delivery does not create a competing limiter,
shader stack, settings store or persistence owner inside libretro.

## Visual enhancements

### Resolution and appearance

Keep internal rendering resolution, final output scaling and texture
enhancement/replacement distinct in capabilities and UI. A large window does
not establish a higher-resolution render; a larger render does not replace
low-resolution textures. Advertise actual supported scales and application
boundaries. Device capability, output goals, resources and user intent set
bounds; do not invent a universal 2×/4× ceiling or assume fractional scales.

Keep the qualified native framebuffer/depth/coverage/TMEM and guest-visible
memory path authoritative. M3-05/E16 qualify enhanced image history and
pending work across scale changes, restore, resource recreation and rollback.
Failure to qualify live changes keeps the choice launch-only; it does not
require a replacement renderer or block native play.

Keep three player choices independent.

- **Appearance.** Original preserves game-selected RDP/VI filtering and stays
  the default. It can use a qualified higher internal scale. Keep 1× with
  original processing available as the reference. Trial one stable Enhanced
  option for clarity in motion. Give players a way to compare and reset it,
  including per-game overrides. Expose supported adjustments for a sharper
  or softer picture.
- **Performance.** [Auto](IMPLEMENTATION_PLAN.md#adaptive-performance-and-quality)
  can adapt qualified settings to the output, device and measured headroom
  within the selected look and manual bounds. Keep style stable across load
  and scene changes. Leave visual preference to players.
- **Optional changes.** Leave texture packs, CRT simulation and game patches
  off by default and enable each separately. Changing appearance must leave
  game behavior, progress and patch selection alone.

Use [matched comparisons](TESTING.md#image-clarity-comparisons) to decide
which effects help. Isolate final scaling, VI resampling and any targeted
horizontal deblur. Disabling all VI filters cannot identify the source of
softness. Evaluate renderer-supported AA, supersampling/downsampling, texture
filter choices and, where meaningful, anisotropic sampling. Test adaptive
sharpening for halos and shimmer, and dither or color precision changes for
banding and lost shadow detail. Preserve native guest-visible results.
Name the stage, supported values and measured cost of each option. Upstream
availability alone does not establish support.

Consider a default change only if players consistently prefer Enhanced in
blind motion comparisons on games held out of tuning, without material losses
in readability, effects, responsiveness or smoothness. If results are mixed,
retain Original and offer a choice. A change to default fidelity needs
[owner approval](GRAPHICS_STRATEGY.md#evidence-and-remaining-decisions).
Preserve saved preferences.

Prefer maintained shader/preset facilities over a new shader engine. Qualify
one import/preset path, parameter changes, cache invalidation and return to
original presentation before a large preset catalog. CRT masks/scanlines,
color/sharpening effects and output upscalers remain explicit presentation
choices with display-resolution and cost evidence. Black-frame insertion,
automatic bezels and broad shader-format compatibility remain later candidates.

### Aspect ratio and widescreen

Identify these as separate outcomes:

- **Original/active game aspect:** preserve the game's qualified display geometry,
  including supported native anamorphic widescreen when that mode is active.
- **Enhanced wider view:** an M6-25 game modification, or a separately qualified
  renderer mechanism, reveals additional world content. It needs scoped
  game/revision evidence rather than a universal switch claim. The Slint player's
  [Wider 3D view](../crates/pinch64-slint/README.md#wider-3d-view) is a choice for
  each game, off by default, and claims no particular game.
- **Stretch:** a deliberate output preference that changes proportions.
- **Crop/zoom:** a deliberate output preference that removes existing image area.

A list of games with a widescreen option can offer instructions; it cannot
establish that the active game mode is widescreen. Retain a conservative
qualified aspect until the mode is known or the user explicitly overrides it.
Keep decoded VI aperture, game-drawn mattes and TV-overscan preferences distinct.
Define how aspect correction interacts with integer sizing and pixel shape.
Check menus, HUDs, text, transitions, region/mode changes and split-screen where
claimed. Neither a first dark frame nor a title/header-family match proves a
safe automatic crop. Provide a reset without altering game content or progress.

### Texture packs

Choose an initial format based on actual paraLLEl-RDP integration feasibility,
maintained reuse, pack demand and provenance; do not promise Rice/GLideN64/RT64
format compatibility merely because another renderer supports it. Establish
stable texture identification, palette/animation/mip/alpha behavior, seams and
framebuffer-texture effects before expanding compatibility. If surface detail
still suffers after presentation improves, compare the original texture with
an edge-aware scaling trial and a known replacement separately. Distinguish
smoothing existing detail from supplying new artwork.

The first workflow imports local assets read-only, previews compatibility and
resource needs, enables a pack for the intended content, exposes loading/failure,
and supports disable/removal. Bound decompression, decoded size, memory, storage
and background work using the actual host/format. Cancellation, a partial cache
or an invalid pack must preserve originals and allow original-texture play.
Key disposable caches by relevant content/pack digest, format and implementation
version; measure cold/warm launch, streaming stalls and sustained memory.
Apply the existing [input trust boundary](ARCHITECTURE.md#untrusted-inputs-and-recoverable-failures).
Record asset terms before redistribution. A hosted catalog or automatic download
service is not part of this package.

### Smoothness, display modes and capture

Separate native game-update cadence, VI cadence, host presentation rate,
interpolated images and deliberate emulation speed. A repeated image is not a
new game update. Interpolation may require scene/transform information and
game-specific cooperation that the current low-level path does not provide.
Evaluate the actual integration first; no renderer switch, RT64 adoption,
universal 60/120 FPS mode or high-level replacement is approved by this plan.

An interpolation pilot must cover disocclusion, UI/2D elements, transitions,
framebuffer effects, visual history and latency while verifying the intended
guest behavior. HDR needs an explicit color/tone-mapping path and SDR recovery;
VRR claims require actual display/compositor evidence beyond selecting a present
mode. These evaluations are independent of ordinary aspect, shader and capture
delivery. Prefer existing recording/streaming tools. Capture must identify raw
or composed output, overlays, cadence and measured overhead; keep sharing
deliberate and capture out of canonical state.

### Where program analysis can help

Use text, sprites, backgrounds and 3D surfaces as test cases. A single frame
can contain all four. Start with a stable preset. Defer runtime classification
unless a prototype beats that preset on games excluded from tuning without
visible switching, per-title rules or material overhead. A universal image
quality score is outside Auto.

For a demonstrated limitation, [M6-01](https://github.com/boburning/pinch64/issues/3)
can investigate verified camera and object transforms, HUD anchors, culling
or level-of-detail information. Start with one use such as wider framing or
motion interpolation. Discard stale information across camera cuts, restores
or code changes and retain ordinary rendering when evidence is absent.
Before claiming generality, freeze the method and try it on a different
engine excluded from development. Record any game-specific data it needs.
If it needs new per-game code, keep the claim specific to the tested games.

Treat extended draw distance, higher geometry precision, lighting and shadow
changes as research questions. A missing object may reflect the game's own
submission or culling decisions. Keep display experiments in M6-20 and any
change to game logic or guest-visible results under explicit opt-in review
in [M6-25](#game-enhancements-and-cheats). Defer material and reflection
upgrades, ray tracing and AI texture reconstruction until a specific use
shows enough benefit over simpler options to justify the cost.

## Game enhancements and cheats

M6-25 supplies the optional game-changing scope under D28. Start with one
redistributable exact-revision pilot and its complete enable/restart/disable
journey, then expand by shared behavior and demonstrated player benefit. The
pilot validates the mechanism; claims about retail games require evidence for
those actual revisions and modes. Do not open a permanent issue per game.

| Family | Required feature evidence |
| --- | --- |
| Widescreen/ultrawide | Verify genuinely expanded view, HUD placement, text, menus, culling, cutscenes, effects and applicable multiplayer/splitscreen. Treat each claimed aspect/mode as supported only within its observed scope. |
| FPS patches | Verify game-update cadence and normal wall-clock play, including timers, animation, physics, scripted sequences, input and audio. Distinguish intentional changes from defects and test the declared combinations of patches. |
| Cheats | Select a documented code-format subset after checking reusable implementations and licenses. Define bounded parsing, conditional codes, activation at guest boundaries, ordering/conflicting writes, code-cache invalidation and state-load behavior. Test invalid and unsupported codes without partially applying them. |
| Modern-control patches | Reuse host remapping where it suffices. Qualify guest-changing aiming/control behavior separately by revision/mode, input polling/range, reconnect, restore and any multiplayer eligibility. |

The [cheat pilot](TESTING.md#cheat-pilot) implements the documented
GameShark subset for `pinch64 cartridge run` and the libretro core. A code
patch in RDRAM takes effect when the program next fills the patched I-cache
line; tests cover KSEG0 code under native, reference and stepped execution.
Headless movies record and replay the codes, and save states restore only
with the cheats they were saved with. A cheat file can name the
cartridge revisions it is for and is refused on any other. The Slint player
opens a game with a cheat file and keeps that play's progress apart
([play a game with cheats](../crates/pinch64-slint/README.md#play-a-game-with-cheats)).
Its list turns single cheats of a file with named cheats or a RetroArch `.cht`
file on and off, before the game starts and from its pause menu.

Keep original content identity, ordered patch recipe/effective content,
guest-affecting runtime configuration and visual-asset/preset identity separate.
Record mechanism, exact revision/digest, recipe version, provenance, applicable
backend/build/modes, conflicts and removal requirements. Patches use M6-19's
existing pipeline; runtime codes use qualified machine mutation boundaries and
the existing instruction-visibility/JIT invalidation contract. No arbitrary
native-code plugin framework or per-game machine fork follows from this work.

Pure host appearance changes do not automatically create another ordinary-save
owner. Changed content or game behavior requires an explicit compatibility and
progress policy, preserving originals and separate progress by default unless
compatibility is established and the user deliberately chooses sharing.
Disabling a cheat cannot undo previous writes or repair a save it changed.
Explain when a clean restart or compatible restore is required and keep safe
progress recovery available. Missing or changed recipes must not silently
substitute a different enhancement or overwrite original progress.

Snapshots, movies and multiplayer agreement identify active guest-affecting
recipes/configuration and reject incompatible combinations before replacing
state or sharing progress. Presentation-only settings remain outside canonical
guest state, while deterministic visual replay may record their sequence or
require fixed presentation. Texture/renderer effects that reach guest-visible
data must follow the guest-affecting contract. Limit rewind, run-ahead, netplay
and achievement/hardcore eligibility to actually qualified combinations and
the applicable frontend/service rules. A display-only label never proves
hardcore compliance. Standalone achievements remain separately staged.

Guest overclocking is a separate, deferred experiment with explicit game/timing
consequences. D22 must never select guest clocks, FPS patches, cheats or other
game modifications to meet a performance target. Automatic enhancement
recommendations can use trusted exact-revision recipes, but activation remains
within explicit user choice and verified scope.

## Speed, input and progress

M4-04/M4-09 can deliver optional fast-forward and slow motion after their normal
pacing path is sound. Specify hold/toggle actions, configurable supported rates,
return to 1×, focus-loss release, effective versus requested speed and a clear
audio policy (for example muting or a separately qualified time-stretch path).
Host scheduling changes wall-clock progression; guest event ordering and clocks
per simulated interval stay intact. Re-anchor host deadlines and audio queues
on speed changes and pause/resume; suspend Auto learning outside normal paced
play. Maximum throughput is host/workload dependent. Restrict networked and
other integrity-sensitive modes through their existing ownership contracts.
This optional slice does not become a prerequisite for closing basic M4 pacing
or shipping beta.

Keep ordinary remapping, C-button access, calibrated stick range/deadzones,
per-player settings, rumble and reconnection in M4-02. Later host mouse/gyro
aiming and accessible hold/toggle alternatives use the same guest input model
and need their own usability/latency evidence. Native N64 Mouse emulation stays
in M6-09; game-memory/control patches stay in M6-25.

The shared hold/toggle model is `pinch64_host::ButtonLatch`, one per controller
port. Selected buttons latch on a new host press and release on the next press;
the stick and other buttons pass through. A frontend observes each host input
sample when it publishes it, so a tap between two guest reads still toggles, and
the guest sees only the resulting buttons at its ordinary sample point.
Releasing gameplay input (focus loss, pause, session end) or applying a new
selection releases every latch. The player saves a selection or a layout on
its session worker like other settings and applies it only after the file is
replaced. The first sample observed after that sets a
new baseline: a button held in it must be released before its next press
counts. A gamepad's first live sample after reactivation, assignment or
reconnection is its baseline in the same way (`ButtonLatch::settle`). A
gamepad that goes missing releases its port's toggles. Latches apply only to live host input. Recorded, scripted and
diagnostic samples bypass them, and a recording stores the latched result. `pinch64_sdl::toggles` stores each
port's selection in the profile's `toggles.bin`, so one port's choice never
changes another's input.

`pinch64_host::ButtonRepeat` is the counterpart for tapping. A selected button
that is held reaches the guest as separate presses, at least three guest steps
down and three up, starting on its first step. A press or gap also lasts until
the guest has read that controller, so a guest that reads rarely gets slower
presses and misses none. One that reads more often than it acts on what it
read can still miss some, or at the worst rate all of them. The session worker applies it to the
sample of each guest step, so presses follow guest time at any speed, input
digests and recordings hold the result, and a scripted sample bypasses it.
`toggles.bin` stores the selection beside the toggles, and one button can't be
both. A room sends the plain button: its players can't see who has help, so a
repeat there would need everyone's agreement first.

`pinch64_sdl::keyboard::Layout` adds left-hand and
right-hand keyboard layouts that reach every control from one side and stay
editable key by key. The Slint player offers both: one-handed layouts on its
Keyboard panel and a Toggle and repeat buttons page per controller. Usability,
assistive-technology and physical-device evidence remain under #423.

M4-03 remains the single progress/state owner. M4-09 distinguishes ordinary game
saves from save states and exposes the qualified save/load/resume actions.
The Slint player keeps five save state slots for each game in its profile, which
load in another version only if it lays states out in the same way (D31), and refuses a state over newer progress.
Each slot also keeps the state that its last save replaced, which a player can bring back. The last load
can be undone, from memory only, until the session ends or restarts. It also
keeps where each of the last eight games, and each game with cheats, ended, by the same rules and without
delaying progress, and the pause menu offers to continue from there.
Optional thumbnails/history and resuming without being asked need bounded
retention, interrupted-write/recovery and compatibility evidence; they must not
turn an incompatible snapshot into loss of ordinary progress. The Slint player
also offers rewind, off by default: it keeps a snapshot for each of the last 30
seconds of play in memory and goes back through them while a key is held, never
past newer progress. Run-ahead
stays conditional under M4-07, with confirmed save/rumble/audio effects and
external-read constraints. Frame advance and movies remain M6-21; define the
guest observation boundary rather than treating a UI redraw as a game frame.
The Slint player's first frame-advance control holds timed play on F9 and
steps one cartridge request per press: to the next VI field start, or to the
request budget while the VI is blank. It reports fields, not drawn frames,
and uses the live input sample. Stepped audio is dropped. Saves are written
through. F9 does not start a recording. During a [solo movie](../crates/pinch64-slint/README.md#record-a-solo-input-movie),
each stepped request contributes its input and trace, including guest audio before muting.

## Native builds

Native builds ([D33](DECISIONS.md#d33-delivery-boundaries)) compile a game's
functions ahead of time for the base runtime. Since
[December 31](DECISIONS.md#december-31-automatic-compilation-is-the-current-main-route)
they are research and no longer the main route. D33 leaves enhancements for built
games open until their evidence exists, so this section adds none and decides
none. The notes below say how the existing roadmap bears on that later
decision.

- **Host-only enhancements** (resolution, output scaling, filtering, shaders,
  capture and speed controls) sit outside the CPU engine. Compiled code must
  keep the interpreted base runtime's guest-visible results, and each claim
  still needs evidence on the engine it is made for. Input, save states and
  progress on the runtime follow [D34](DECISIONS.md#d34-delivery-boundaries).
- **Game modifications** (M6-25) keep their two mechanisms. A file patch,
  prepared by M6-19, gives different exact content, so a code map or compiled
  function made for the unpatched game cannot be assumed to apply to it.
  Runtime cheats keep the content's identity and must follow the existing
  instruction-visibility and invalidation contract, including for compiled
  code.
- **Compiled code keeps the runtime's timing.** Native builds run on the base
  runtime, whose timing is coarser than the exact machine's
  ([D34](DECISIONS.md#d34-delivery-boundaries)). The owner decided on December
  28, 2026
  ([recorded on #2299](https://github.com/boburning/pinch64/issues/2299#issuecomment-8160437389))
  that compiled code adds no second, looser timing mode for now: speed work
  keeps guest-visible results identical to the interpreted base runtime. A
  looser named profile
  ([#2230](https://github.com/boburning/pinch64/issues/2230)) is taken up again
  when a new mark exists, after the base runtime's time split is measured on
  the target device
  ([December 28 direction](DECISIONS.md#december-28-speed-direction-for-native-builds)).
  Slowdown removal, which the
  native builds proposal describes as a per-game timing setting, is not
  decided here; guest overclocking stays the deferred experiment under
  [Game enhancements and cheats](#game-enhancements-and-cheats).
- **Higher frame rates and a wider view** depend on the game or on scene
  information, as [Smoothness](#smoothness-display-modes-and-capture) and
  [program analysis](#where-program-analysis-can-help) say. A faster CPU
  engine does not supply either. A code map may help M6-01 find transforms or
  anchors; that is a research question, not a commitment.
- **The exact machine stays the reference.** Route comparisons between patched
  and unpatched content are one option for M6-25 evidence of a patch's
  declared effect, not a new requirement.

Nothing here authorizes a second renderer, an adopted recompilation stack or a
universal enhancement switch.

## Qualification and completion

Use [enhancement qualification](TESTING.md#enhancement-qualification) and the
existing host/evidence policies. Every delivered family states its scope,
default and opt-in behavior, owner, supported values/modes, application boundary,
progress/state implications, measured cost and fallback. Global intent,
per-game overrides, Auto and inheritance remain distinct; show requested and
effective values, source, reason and reset. Expose these capabilities through
the Slint frontend and shared Rust player services under the [future-work routing](SLINT_MIGRATION.md#future-roadmap-work).
Headless and libretro remain independent of the UI toolkit. Existing enhancement
owners, dependencies and optional scope remain unchanged.

Keep native/control comparisons at the behavior being claimed. A host-only
enhancement preserves relevant guest state and events; a game modification is
tested against its declared intended effects and unchanged surrounding behavior.
Use focused fixtures and representative scenes, then the claimed interactions
with states, input, multiplayer, pacing and resources. No exhaustive Cartesian
matrix, per-game CI job or additional mandatory hardware lab is required.

Each issue records delivered, pending, narrowed, deferred or rejected families
with evidence and the next usable slice. The first aspect/capture or recipe
pilot does not close its broader package. Finish a package only when its scoped
families have explicit outcomes and remaining work has a named owner. Later
texture packs, HDR or interpolation never hold an independently qualified early
presentation slice. A defer/reject decision names the limitation and the
evidence that would justify reconsideration; an unspecified 'later' is not
completion.

## Primary references

Reviewed December 9, 2026. These describe upstream capabilities and design
constraints, not Pinch64 implementation or compatibility. Recheck and pin any
dependency or incorporated artifact when adopting it.

- [Mupen64Plus-Next options and features](https://docs.libretro.com/library/mupen64plus/):
  separate resolution/aspect choices, texture packs and frontend conveniences.
- [ParaLLEl N64 options](https://docs.libretro.com/library/parallel_n64/):
  renderer-specific filtering, VI/downsampling, input and display controls.
- [paraLLEl-RDP upscaling design](https://www.libretro.com/index.php/parallel-rdp-how-the-upscaled-rendering-works/):
  native/enhanced memory domains, feedback, precision and 2D edge cases.
- [RT64](https://github.com/rt64/rt64): limited-game widescreen/interpolation,
  additional scene information and patch/port cooperation. Its documented
  capabilities do not establish a drop-in general emulator integration.
- [RetroArch shaders](https://docs.libretro.com/guides/shaders/) and
  [run-ahead](https://docs.libretro.com/guides/runahead/): frontend facilities and
  state/performance prerequisites.
