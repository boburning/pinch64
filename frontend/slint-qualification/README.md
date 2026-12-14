# Slint qualification experiment

This isolated experiment evaluates Slint 1.19.1 against the existing standalone
session services. It is not a second supported product frontend and does not
replace the Qt player. Its separate Cargo workspace and lockfile keep Slint out
of ordinary builds, headless diagnostics and libretro.

The experiment uses the unchanged `pinch64-qt` Rust worker, including production
cartridge preparation, persistence, settings, SDL input/audio, pacing and
paraLLEl-RDP. That crate does not depend on the Qt SDK. Its Rust service types
are private; a small C++ adapter includes the authoritative Qt `bridge.h` and
copies a reduced observation into the probe. This temporary reuse proves a
boundary, not that a production migration has removed the C ABI or C++.

The worker coalesces wake-ups into Slint's event loop. SDL service polling runs
on the GUI thread every 8 ms. A frame is copied once from the callback's
borrowed RGBA bytes into a `SharedPixelBuffer`, then moved into a Slint image.
The callback does not retain the borrowed pointer or re-enter the worker.
The game aperture stays 4:3, independently of the scanout buffer dimensions.
The UI places its pause overlay over this actual image. The experiment does
not implement native GPU image sharing.

## Build

From the repository root, install the Rust toolchain in `rust-toolchain.toml`,
CMake, a C++17 compiler, the ordinary SDL build prerequisites from the desktop
guide, and Slint's Linux fontconfig/X11 development prerequisites. Follow the
repository's renderer setup and initialize its pinned submodule:

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo build --locked --release --manifest-path frontend/slint-qualification/Cargo.toml
rustc --edition=2024 frontend/qt/tests/make-fixture.rs -o target/make-slint-fixture
target/make-slint-fixture target/slint-fill.z64 target/slint-alternate.z64
```

Keep build outputs specific to this checkout. The release executable is
`frontend/slint-qualification/target/release/pinch64-slint-qualification`.
The authored fixture uses the same redistributable IPL3 and test cartridge
source as the existing Qt workflow; it is not a retail game.

## Run a window

Use a usable Vulkan implementation for the guest renderer. The normal probe
selects a Winit window with Slint's software renderer. This is a CPU-frame
baseline, not the intended final acceleration choice.

```sh
SLINT_BACKEND=winit-software \
frontend/slint-qualification/target/release/pinch64-slint-qualification \
  --cartridge target/slint-fill.z64 \
  --profile target/slint-qualification-profile
```

Open accepts the displayed local path. Pause/Resume, Escape, End session and
Fullscreen route to the actual controls. The probe loads production keyboard,
gamepad, stick and setup settings; its experiment workload explicitly selects
4 MiB memory. Ordinary SDL gamepad polling is retained. Full controller menu
navigation, reassignment/reconnection UI, native file picking and archive
choice are outside this bounded UI. Do not use it with a normal user profile.

A profile directory must either be new or contain the probe's
`qualification.profile` marker. This limits accidental use of ordinary
progress; it is not an access-control mechanism. A normal close records an
intent, then uses a current production observation to cancel an opening or ask
the session to end. It hides only after observed Home with no pending work.
A refused end clears that intent and preserves the live session for recovery.

## Reproducible semantic journey

`--report PATH` runs a bounded journey with a 120-second deadline and writes
JSON containing completed observations. Named actions are found through the
free `i-slint-backend-testing` element/accessible-label API. Gameplay input is
dispatched through Slint's window key event path. The test waits for actual
worker phases and renderer pixels rather than treating request acceptance as
completion.

```sh
SDL_AUDIO_DRIVER=dummy SDL_VIDEO_DRIVER=dummy \
frontend/slint-qualification/target/release/pinch64-slint-qualification \
  --headless --cartridge target/slint-fill.z64 \
  --profile target/slint-journey-profile \
  --report target/slint-journey.json \
  --captures target/slint-captures
```

`--headless` explicitly installs Slint's testing backend with its **real
software renderer**, system time and event-loop threading. It can rasterize
the composed window to PNG through `--captures`; it does not substitute fake
pixels for emulation. The guest renderer still executes paraLLEl-RDP on the
selected Vulkan device. Mesa lavapipe is suitable for this scoped software
test. With `SDL_AUDIO_DRIVER=dummy`, the production audio path remains in use
and produced batches are observed. This does not qualify a speaker, callback
timing, latency or audible quality.

The journey opens the fixture, requires red renderer output, presses its A
binding and requires green output, sends a window-inactive event while A is
held and requires red again, pauses and checks stable guest fields, inspects
the overlay, requests resize/fullscreen, resumes, presses B to advance SRAM,
and ends through the shared writer. Run it in a second process with the same
isolated profile to check ordinary cold reopen. A focused routed-key check also
requires Slint Return to press/release production Start bit 17, and literal
`<` to leave gameplay keys clear. Expectations come from the production default
bindings and key order, independently of the probe's translator. The fixture's first SRAM word
is big endian: fresh SRAM starts erased (`0xff`), so the boot's MIPS `ADDIU`
wraps its first word to 0 and B advances it to 1. A new normal journey should
finish at **1**, and a second process using that save should finish at **3**.
The rest of the save is independently checkable against the fixture source.

### Save conflict and recovery

Use a **separate fresh profile** and add `--exercise-conflict`. This option is
destructive to the deliberately isolated fixture save: it replaces the first
word with `0x42` while the guest is paused. It requires the expected 32 KiB SRAM
and exactly one cartridge save, then requests End session. The session must
remain paused and visibly blocked, and the external replacement must survive.
The semantic **Copy saves and end** action uses the existing production copy
operation. The probe verifies the complete copied live bytes and completion
receipt, requires Home only after success, and rechecks that the external bytes
are unchanged. The recovery copy is under `PROFILE/recovered/Pinch64-copy-1`.
The test does not silently replace the conflicting profile file with its copy.
Before recovery it also sends a real Slint window-close request, waits for a
completed refused Return, and requires the paused window to remain visible.

For the separate close-during-open regression, use another fresh profile with
`--report PATH --exercise-close-opening`. This invokes Open semantically and
immediately sends `WindowEvent::CloseRequested` before the first current poll.
The window must remain visible at that point, then reach observed Home with no
pending operation before it hides. This is a logical close test in the selected
backend; the headless run does not qualify a native window manager.

The JSON records failure and exits nonzero on an unmet condition. Do not turn a
failed or unavailable host path into a passing fallback. `--headless` must be
chosen explicitly; a failed native backend does not trigger it automatically.

## Evidence limits

Headless rendering and synthetic active-window events do not qualify a native
window manager, physical display latency, fullscreen, a native file dialog,
device hotplug, a real screen reader or the audio endpoint. Semantic inspection
of this small UI does not qualify every future player screen. The source keeps
the native Winit path available for the next host run, but that availability is
not a passed run.

The probe is deliberately much smaller than the Qt player. Do not compare its
binary size or clean build time with the complete Qt application as if features,
debug symbols, compiler caches or dependencies were equal. Compile-time debug
metadata is enabled for semantic inspection. A production Slint adoption still
needs a safe public Rust session API, the full accepted workflow cohort,
packaging/notices, and a justified renderer/backend choice.

Shared production package versions are aligned with the root lockfile; Slint
can unify additional transitive features (including compression backends).
Record the actual resolved dependency and feature closure when comparing.
The repository audit owns the recommendation and outstanding host qualification.
The separate [dependency review](DEPENDENCIES.md) passes source policy but
fails advisory and license policy. Root `Required` excludes this workspace's
lockfile and cannot qualify those dependencies. No graph or policy exception
was applied to make this experiment pass.

## Next native rendering trial

The optional `native-gpu` feature enables Slint's documented FemtoVG/WGPU
renderer while retaining the same CPU-frame input and worker. It is an explicit
next trial, not the selected production renderer or a qualified build here:

```sh
cargo build --locked --release \
  --manifest-path frontend/slint-qualification/Cargo.toml --features native-gpu
SLINT_BACKEND=winit-femtovg-wgpu WGPU_BACKEND=vulkan \
frontend/slint-qualification/target/release/pinch64-slint-qualification \
  --cartridge target/slint-fill.z64 --profile target/slint-native-profile
```

Record the actual backend, graphics API, adapter and driver, and verify that the
requested settings took effect. A backend request alone is not evidence. The
Winit backend can fall back to another native renderer, including software,
when the requested renderer fails. A successful native launch therefore does
not qualify GPU rendering; treat an unobserved or software result as unmet GPU
acceptance. `backend-winit-x11` supports Windows but limits this Linux trial to
X11; native Wayland remains separate. Enabling `native-gpu` can change Winit's
implicit renderer preference; use the explicit selection in the command.
The explicit `--headless` path always selects the testing/software backend.
The first native comparison targets the qualified Windows host; Linux packaging
and workflow smoke remains required before any product cutover. This CPU-frame
trial is separate from importing Granite Vulkan images into another device or
queue ownership model.

In PowerShell, the corresponding native launch is:

```powershell
cargo build --locked --release --manifest-path frontend/slint-qualification/Cargo.toml --features native-gpu
$env:SLINT_BACKEND = "winit-femtovg-wgpu"
$env:WGPU_BACKEND = "vulkan"
.\frontend\slint-qualification\target\release\pinch64-slint-qualification.exe `
  --cartridge .\target\slint-fill.z64 --profile .\target\slint-native-profile
```

See [recorded qualification results](EVIDENCE.md) for executed scope,
source hashes, the staged launch and remaining gates.
