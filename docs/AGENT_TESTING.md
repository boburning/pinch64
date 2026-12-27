# Agent control and testing roadmap

The December 9, 2026 owner request approves this staged D20 scope. It extends
the [implementation plan](IMPLEMENTATION_PLAN.md#7-milestone-roadmap-and-work-packages);
issues and [Project #3](https://github.com/users/boburning/projects/3) own live
status. These are delivery and acceptance requirements, not claims that the
interfaces or qualification already exist. Detailed APIs remain implementation
choices under the existing architecture and dependency policies.

The first useful result is concrete: two agents independently launch the same
public diagnostic in isolated sessions, control it, obtain explicit outcomes,
and hand an intentionally failing run to another agent with a working
reproduction command. Extend the production session and existing diagnostics
to achieve that result. Keep host automation outside the deterministic machine.

## Choose an existing interface

Start with the interface that exercises the claim. These routes already have
their own commands, result contracts and qualification limits; an agent does
not need a dedicated emulator MCP server to use them.

| Task | Entry point | Evidence boundary |
| --- | --- | --- |
| Identify a raw cartridge without starting it | [Cartridge inspection](REFERENCE_DIAGNOSTICS.md#cartridge-image-inspection) | Normalized identity and default hardware choices; no saves or player settings are opened. |
| Run a public case or reproduce its first failed comparison | [Case runner](../cases/README.md#command) | Versioned JSON, explicit outcomes and bounded trace windows. One invocation can run several manifests. A failed final comparison is not necessarily the first divergent instruction. |
| Script gameplay or compare a replay | [Headless runs](TESTING.md#headless-cartridge-field-runs), [routes](TESTING.md#routes), [TAS replay](../tools/bench/README.md#test-gameplay-with-a-tas-recording) | Guest input and output on the declared engine; no inference of physical input, audible delivery or full-game compatibility. |
| Control a live SDL diagnostic session | [Agent control](../crates/pinch64-desktop/README.md#agent-control), [Python caller](../tools/desktop-control/pinch64_control.py) | Session capabilities, observations and retry-aware operations belong to this adapter. This does not exercise Slint controls. |
| Inspect and activate Slint controls | [Development MCP](TESTING.md#inspect-the-slint-player), [frontend qualification](TESTING.md#frontend-integration-qualification) | Reuses Slint's opt-in development server and real callbacks. Headless semantic checks, screenshots and native input/presentation remain distinct evidence. |
| Inspect reference CPU execution | [Reference diagnostics and GDB remote](REFERENCE_DIAGNOSTICS.md#gdb-remote) | Supported reference CPU operations; consult the guide for unavailable engines, registers and memory ranges. |
| Inspect native preparation or compare program evidence | [Source-analysis workflow](TESTING.md#decompilation-assisted-diagnostics), [map coverage](../tools/bench/README.md#measure-the-share-of-a-run-inside-a-code-map) | Existing producers and bounded artifact analysis; retain provenance, uncertainty and private-input restrictions. [D33](DECISIONS.md#d33-delivery-boundaries) owns native-mode authorization. |
| Select verification, wait for CI or recover work | [Task index](README.md#start-resume-or-deliver-work), [CI wait](DEVELOPMENT.md#wait-for-ci) | Repository workflows and GitHub remain authoritative for delivery. These operations do not need another emulator control transport. |

Use the owning guide for output filters and supported capabilities. Keep large
traces and captures in local artifacts and retrieve the relevant observations.
Capability descriptions do not establish that a requested backend executed or
that a required comparison passed. Any future MCP adapter remains subject to
the shared-control and qualification requirements below.

## Baseline and ownership

The source audit at [`5d7e5a4`](https://github.com/boburning/pinch64/tree/5d7e5a44a1a17c3d30ece0efdeb911b92d6b4ee7)
found existing [case/result contracts](../cases/README.md), SDL virtual-device
tests, four-port cartridge scripts and recordings, captures, and a
[Linux uinput verifier](../tools/virtual-gamepad/README.md). The verifier's
single-pad `verify` uses stderr and timed holds. Its `ports` mode exercises
four distinct pads through the SDL diagnostic control endpoint. Use the
[scope for each mode](../tools/virtual-gamepad/README.md#scope).
The [SDL agent endpoint](../crates/pinch64-desktop/README.md#agent-control)
implements local diagnostic control. The [Slint checks](TESTING.md#frontend-integration-qualification)
cover standalone interaction. Check semantic behavior and native event
delivery separately. [W4](SLINT_MIGRATION.md#5-work-packages-and-execution-order)
uses production commands, observations and independent expectations under #370.
SDL, libretro and Android diagnostics retain their own scope. The table below
defines the remaining shared and adapter qualification.

| Delivery | Owner | Acceptance added by this roadmap |
| --- | --- | --- |
| Shared session control and observations, from runnable M2 slices | [M2-07 #454](https://github.com/boburning/pinch64/issues/454) | Production-path commands, observable readiness/completion, bounded execution, capabilities, isolation, cancellation and reproducible run evidence. |
| Controller automation | [M4-02 #35](https://github.com/boburning/pinch64/issues/35), consuming M2-07 | Session-owned SDL virtual devices; complete raw host state and sampled guest results; simultaneous four-port input, assignment, disconnect and feedback. Reuse uinput for OS-visible tests. |
| Safe progress and repeated runs | [M4-03 #36](https://github.com/boburning/pinch64/issues/36) | Isolated cartridge/Pak owners, real durable commits and cold relaunch, interrupted writes and cleanup; qualify snapshots on their actual renderer/engine path. |
| Frontend control and semantic observation | [M4-09 #370](https://github.com/boburning/pinch64/issues/370) | Stable semantic controls, focus/modal/readiness state, actual UI interaction and ordinary recovery through the same session operations. |
| Guest and host output | [M4-04 #11](https://github.com/boburning/pinch64/issues/11) | Separate guest framebuffer/PCM from window presentation and audio output; capture freshness, delivery, route changes and real pacing. |
| Android | [M4-05 #12](https://github.com/boburning/pinch64/issues/12) | Native input, picker/permission, lifecycle, surface/audio and process-death evidence using shared run semantics where applicable. Android release scope remains separate. |
| External frontend | [M4-06 #13](https://github.com/boburning/pinch64/issues/13) | Actual libretro frontend input, capabilities, callbacks, persistence and restore; retain frontend ownership. |
| Reusable scenarios and failures | [M5-01 #38](https://github.com/boburning/pinch64/issues/38), from M2 onward | Supported public fixture discovery/build, independent expectations, bounded reports and successful reproduction by a second agent. |
| Backend and performance evidence | [M3-02 #2](https://github.com/boburning/pinch64/issues/2), [M3-04 #8](https://github.com/boburning/pinch64/issues/8), [M3-07 #10](https://github.com/boburning/pinch64/issues/10), [M5-03 #40](https://github.com/boburning/pinch64/issues/40), [M5-04 #15](https://github.com/boburning/pinch64/issues/15) | Identify actual executed backend/device, coverage/fallback, cold/warm state, tracing cost, pacing and contention. Reuse existing measurements. |
| Packaged handoff | [M5-05 #41](https://github.com/boburning/pinch64/issues/41) | Reproduce from the delivered package and fresh documented setup; verify deliberate diagnostic export and recovery. |

M2-07 starts on accepted M0/M1 contracts and available M2 session behavior.
It does not wait for all of M2-06 or renderer-backed restore, and does not
block independent M2/M3 work. M4/M5 integrations consume relevant delivered
slices; they do not each invent a protocol. Preserve closed M0/M1 acceptance.

## Session control and observations

Provide a small opt-in local interface over the same application/session
operations used by the frontend: load declared content/configuration and
starting media, start, set pause state, advance to a bounded condition,
explicitly defined reset, capture, and stop with persistence/cleanup completion.
Reuse the CLI and structured result contracts. Select a transport for an actual
consumer; an MCP adapter may later be a thin caller, with no second emulator
control model or mandatory service.

Use idempotent setters where appropriate. For retry-sensitive operations,
associate request identity with queryable status so an uncertain reply cannot
silently duplicate input, reset, or save effects. Distinguish accepted/queued,
applied/completed, failed, and unavailable operations. Identify the actual
guest boundary at which an input or command took effect. Keep the host command
and event pump responsive while the guest is paused.

Return compact coherent observations associated with a session and timeline
generation. A reset, restore or content replacement must not allow old replies,
captures or asynchronous work to be accepted as the new run. Include as applicable:

- Effective content/configuration and starting save/Pak identity; supported
  operations and runtime renderer, input and restore capabilities.
- Guest progress and stop reason, port/device assignment, requested input and
  input actually sampled at the defined boundary.
- Guest video identity and freshness, presented-image identity where observed,
  guest audio sample count/rate/completeness, host audio progress and save outcome.
- Actual execution/rendering backend and device, attributable work and fallback
  reasons, including an explicit unavailable observation.

Requested fields, retired guest work, produced frames, presented frames and UI
readiness are different observations. A halted guest, blank output or reused
last frame cannot satisfy an unrelated gameplay or presentation objective.
Emit structured early startup failures when structured output is requested.
Keep observation side-effect-free; diagnostic inspection must not issue guest
MMIO reads or advance guest time.

Use bounded guest execution and separate host deadlines. A responsive cancel
releases input and stops owned work. A supervisor must also handle a frozen
process that cannot report its own failure: preserve available evidence,
terminate/reap only owned processes and release owned virtual devices/endpoints.
Distinguish guest budget exhaustion, guest halt, process timeout and runner error.
Keep ordinary snapshots/events small; detailed traces and captures are opt-in,
bounded and explicit about truncation.

## Controller delivery

SDL virtual devices live in the input-owning process. Drive them through the
local control surface, apply updates through SDL's normal polling/event path,
and observe the mapped guest input. A separate SDL helper process is not an
OS-visible controller. Extend the existing Linux uinput verifier for external
applications such as RetroArch and report unavailable host/device permissions.

Use complete button/axis state with explicit device and port identity. Define
when a multipad update is sampled so sequential command arrival cannot create
an unintended mixed state. Cover buttons, analog center/cardinals/diagonals,
triggers, C-button mapping, simultaneous four-port use, extra-device policy,
remapping, identical-device assignment and reconnection. Connected neutral and
disconnected are different states. Release held input on focus loss, detach,
EOF, cancellation and session exit according to the host input policy.

Replace the helper's stderr matching and fixed input holds with readiness and
consumption observations where the tested application supplies them. Record
rumble requests, per-port routing, zero/stop and cleanup through supported
callbacks or OS feedback; keep any FFI boundary narrow. Software feedback does
not prove physical motor behavior. Direct N64 scripts prove a different path
from SDL device state, OS-visible input or physical hardware; retain that
attribution in every report.

Windows/macOS system-wide virtual devices remain optional host qualification
when a concrete external-application test requires them. Evaluate maintained
tools, signing, installation, licensing and offline operation at adoption;
retired or licensed drivers are not routine agent prerequisites. Android tests
its own native input route. No additional controller framework is selected here.

## Reproducible scenarios and failure reports

Each scenario declares content identity, effective configuration, required
capabilities, initial save/Paks or a qualified checkpoint, controller topology,
relevant cold/warm cache state, expected observations and completion. Use unique
profiles, writable media, outputs, device/session identities and local endpoints
for parallel agents. Preserve originals and ordinary user data. Cold boot plus
recorded input is useful immediately; report unavailable checkpoints honestly.
Use the [save-seeded scene procedure](TESTING.md#save-seeded-scenes) when an
existing ordinary save shortens an active investigation.

Reuse the authored diagnostic cases and build commands. Add discoverable,
redistributable probes as their behavior is implemented: four-port input,
known video geometry, known audio tones/samples, a persistent save counter,
rumble on/off and intentional failure. A probe must not depend on an incidental
temporary output created by running an unrelated test. Preserve source,
redistribution rights and independent expectation provenance. Gameplay scenarios
name observable objectives rather than treating elapsed minutes as success.

For persistence, modify progress through the guest, wait for the normal writer's
commit result, stop, cold relaunch and verify the durable guest/file contract.
A diagnostic buffer dump or snapshot round-trip alone does not qualify that path.
Exercise actual interruption/recovery at the owning boundary when introduced.

A bounded local report links the exact build and relevant dependency/backend
identity, scenario and content/config/save hashes, input/session operations,
last completed acknowledgment, progress/terminal reason, expected/actual
observations and a reproduction command. Attach selected logs/traces, guest or
window captures and optional audio with capture stage, session/boundary and
freshness metadata. State omitted/truncated data and missing prerequisites.
Use the existing pass/fail/skip/unsupported/timed_out/error result contract;
missing required evidence is not a pass. Private ROMs, saves and game-derived
captures remain local; public reports use cleared fixtures and minimal metadata.

Prove handoff with a second isolated run from documented inputs, including a
deliberately failing expectation. Add richer first-divergence search or reducers
when an actual investigation justifies them. User movie tooling, homebrew/debugger
products and external launcher integration remain [M6-21, M6-22 and M6-24](PRODUCT_ROADMAP.md#delivery-sequence).

### Reclassifying a failure

When similar failures recur, keep the original bounded local observations
separate from a versioned grouping rule. Reclassify a saved report without
rerunning the game. Preserve the original result and link each derived group
to its input. Test two similar symptoms with different causes and a missing
observation that must remain unknown. Use only relevant fields such as the
first failed device operation, fallback reason or renderer mode.

For a second isolated replay, reconstruct allowlisted settings from validated
data, check content and save identities, and compare effective settings and
the first failed boundary. Report unavailable capabilities or mismatches.
Never execute commands or reuse output destinations supplied by a report.
Keep private inputs local and retain one [public inventory](TESTING.md#compatibility-evidence-levels).

## Frontend and platform qualification

Expose stable semantic identity, accessible role/name/value, enabled/selected
state, focus, modal ownership, readiness and actionable errors through the
selected toolkit's supported facilities. Repeated content rows use content
identity, not list position. Agents may use the shared session API for setup,
but UI acceptance must exercise real controls, input/accessibility routing and
production callbacks. A rendered game's viewport does not imply an application
accessibility tree for the game's own controls.

Evaluate the selected toolkit's native automation before adding a wrapper,
including dependency/version and license constraints at adoption. This scope
does not change D13 or choose a toolkit for its agent integration alone. Use
actual Android system UI automation for picker/permission workflows where useful.

Qualify distinct guest and host output. Capture the guest framebuffer and the
actual app window when presentation is under test; a correct offscreen buffer
does not prove a visible, correctly scaled viewport. Compare guest PCM separately
from resampling, queued/delivered host audio or output capture. Record rate,
sample completeness, expected silence, underruns and delivery where observable.
Unpaced execution does not qualify real-time audio or presentation quality.

Add focused scenarios as their owning features ship: choose/cancel/unreadable
content; lost picker permission/storage access; failed/full/interrupted saves;
held-input disconnect and focus loss; pause/resume; minimize/resize/surface
recreation; relaunch and Android background/process death; stale asynchronous
work after reset or replacement. Inject faults at existing boundaries for a
concrete failure, while keeping successful integration through production paths.
Do not build a generic fault framework before a demonstrated need.

Identify the backend that executed the measured work, the actual device and
fallback. Separate cold/warm and traced/untraced runs; account for competing
agent load before performance conclusions. Reuse scoped local/cloud capacity
and the [qualification rules](TESTING.md#agent-control-and-reproduction-qualification).
This roadmap adds no recurring platform/game matrix, hosted service or automatic
diagnostic upload. Physical-device and release claims retain their own evidence.
