# Pinch64 Qt player

**Frozen baseline — December 18, 2026.** The maintainer approved the
[Slint big-bang replacement](../../docs/SLINT_MIGRATION.md) under
[M4-09 / #370](https://github.com/boburning/pinch64/issues/370). Stop new Qt/QML
features, bridge/tooling expansion and Qt-only qualification. Checkpoint active
work and carry reusable Rust changes, fixtures and behavior into the migration.
The commands and descriptions below document the currently implemented player
for baseline inspection and porting. Existing builds, CI and published source
remain until the migration replaces their active consumers; this notice does
not claim Slint is already implemented. See the
[product design and brand handoff](../../docs/FRONTEND.md#product-design-and-brand-sources).

## Build and stage

Use the repository's Rust toolchain, CMake 3.24 or newer, a C++17 compiler and
Qt 6.12.1 or a later qualified patch in the Qt 6.12 series. Use the open-source
SDK for your native compiler (`gcc_64` on Linux, `msvc2022_64` for x64 Windows
in a Visual Studio Developer shell) with Qt Tools, whose `lrelease` compiles
the English plural forms into the player. Linux x64 building and staging were
exercised on Ubuntu 24.04 (glibc 2.39). Include the SDK's ICU archive when
installing Qt manually on Linux.
Use the Qt runtime dependencies for your platform plugin, such as the XCB
libraries for an X11 session. The emulator needs a working Vulkan loader and
device regardless of the Qt scene-graph backend.

See the [Qt supported configurations](https://doc.qt.io/qt-6.12/supported-platforms.html)
and [Qt 6.12.1 release announcement](https://www.qt.io/blog/qt-6.12.1-released).

Install the [source-built SDL prerequisites](../../crates/pinch64-desktop/README.md#building).
Linux builds use the XCB library and headers (`libxcb1-dev` on Debian/Ubuntu)
to handle X11 keyboard focus and repeats. Qt SDK discovery also needs the
OpenGL development files (`libgl-dev`), including for the software
scene-graph test.

From the repository root, set `QtSdk` to the Qt installation prefix and run:

```sh
git submodule update --init third_party/parallel-rdp-standalone
cmake -S frontend/qt -B target/qt -DCMAKE_PREFIX_PATH="$QtSdk" -DCMAKE_BUILD_TYPE=Release
cmake --build target/qt --config Release --parallel
cmake --install target/qt --config Release --prefix "$PWD/target/qt-stage"
```

For a committed install with a file inventory, use the
[standalone player candidate](../../tools/package/README.md#standalone-player-candidate).
Give each checkout its own CMake build and stage directories. CMake selects
the native Rust target and keeps its Cargo intermediates and archive in the
configured build tree.

Use `$env:QtSdk` in PowerShell. Launch `target/qt-stage/bin/pinch64` from
any working directory. On Windows the install puts `pinch64.exe`, its DLLs
and the Visual C++ runtime at the top of the stage, so launch
`target/qt-stage/pinch64.exe`. A Windows build directory configured before
that layout keeps `bin/`; use fresh build and stage directories.
`tools/package/qt.py` passes `-DMSVC_REDIST_DIR` for the toolset's runtime;
a manual configure may need it on a newer Visual Studio.
A local cartridge can be selected in the file picker, dropped on Home as a
single copy-capable local file, or passed as a positional path. The picker, drop target and positional
argument accept raw cartridges and standard single-volume ZIPs using Store or
Deflate. A ZIP with one game opens immediately. Use the chooser for multiple
games. Use the arrow keys to highlight a game and Enter to open it. Names
wrap in the list. When a name is taller than the list, keep pressing Down or Up
on the keyboard or D-pad to read it before moving to another game. Long paths
keep their beginning and end. If labels match or a name already
looks like it ends in a revision hint, the player
adds the cartridge header version and the first eight SHA-256 digits of the
uncompressed member in its original byte order. These are display hints.
Use the row number to distinguish identical entries. The game’s normalized
bytes still determine which save it uses. With controller 1, use the D-pad
to highlight a game, the bottom face button to open it, and Back to cancel.
Release the confirming button before using it in the game. Press Cancel to
abandon preparation or selection. Game data stays in memory and the original
ZIP stays in place.
Raw and ZIP aliases use the same canonical save. The supported envelope uses a
classic directory followed immediately by its ZIP end record. ZIP64 directories,
split and password-protected ZIPs, and other archive formats are outside this
build's scope.

**Game setup** on Home controls memory, solo pause, controller connections and Pak
choices for games opened in this window. Choose **Save as defaults** to
reuse them across launches in this profile, including positional startup.
Fresh profiles and **Use built-in setup** select Auto for memory, connections
and accessories, with solo pause off. Existing profiles keep their choices,
including No accessory. To keep the built-in choices, choose **Save as
defaults**. Neither action changes saves, cards, keyboard or gamepad bindings.

**Console memory** defaults to Auto, which installs the Expansion Pak (8
MiB) unless homebrew declares it unused in its `ED` header. The Pak is
backward compatible, and many games and ROM hacks need it without declaring
it. Choose **Standard (4 MB)** for a game that misbehaves with the Pak. It
forces the base console even for a Pak the header or a [verified
revision](../../docs/HARDWARE_RESEARCH.md#expansion-pak-requirements)
requires. In that case the player explains how to return to Auto.
**Expansion Pak (8 MB)** overrides a declared unused Pak. End the session
and reopen to change memory. Restart and temporary restores keep the active
hardware. All choices share the same cartridge save.

To save a controller or Pak choice for one game, pause it, open
**Controllers…** and scroll to **Next launch of this game**. Each port
has two buttons. Cycle the connection through Auto, Connected, Empty
and Use profile. Cycle the accessory through No Pak, Controller Pak,
Rumble Pak, Auto and Use profile. **Auto** shows the recommendation for
that port. It selects a Rumble Pak on port 1 for VoidStrider64 v0.6a,
Star Fox 64 (US revision 1) and Super Mario 64 (Japan revision 3,
Shindou Edition). It selects Rumble Paks on all four
ports for Driving Strikers 64 release_103. These
[recommendations](../../docs/HARDWARE_RESEARCH.md#controller-accessory-recommendations)
match exact releases. Free64Doom v0.23 and Doom 64 (US revision 0)
each get a separate save card on port 1.
A per-game Auto choice leaves other slots empty even if the profile
supplies a card. The card file stays intact. Choose Controller Pak for a
game that stores progress on a card and Rumble Pak for a different game.
**Use profile** clears just that choice. The running game, mounted cards
and temporary state stay unchanged. End the session and open the game
again to use the new choices.

A change on Home takes priority for this window, even if you explicitly
choose Auto or No accessory. **Use built-in setup** does this for all four ports
and accessories. To undo all four ports’ window choices, return Home and
choose **Game setup → Clear port overrides**. This discards unsaved
connection and Pak choices. Memory and solo pause stay as set. Each
connection and Pak uses its saved game choice, then the profile defaults
loaded at startup or last saved in this window. If setup could not be
read, the fallback is Auto connections with no Pak. No files are written. An Empty
port keeps its preference without opening a card. Selecting Controller Pak
uses the same shared profile card as the equivalent Home choice.

Raw images, byte-order variants and ZIP members with identical normalized
cartridge bytes share the same choices. The profile file
`ports-<lowercase SHA-256>.bin` contains `P64PRT`, a version byte,
the 32 digest bytes and four connection bytes (0 Auto, 1 Connected,
2 Empty, 3 Use profile). Version 1 inherits all accessories. Version 2
appends four Pak bytes (0 No Pak, 1 Controller Pak, 2 Rumble Pak,
3 Use profile). Version 3 adds 4 for Auto. Version 4 adds 6–9 for
profile cards 1–4. Code 5 is reserved. The player writes the earliest
version that can express the choices. Clearing the last Pak override
writes version 1 again.
A damaged, mismatched or unsupported file stays untouched. The player
uses Home settings and **Controllers…** shows a warning. If this would
mount a profile card automatically, launch stops before opening progress.
The unreadable file could have assigned a different card. In **Game setup**,
choose **No accessory** for each affected port or select **Controller Pak**
again to use that port’s same-numbered card. Choose **Open paused** to
check the cards before playing. Close the player and move the affected
settings file aside to start over. A missing settings file uses the
profile as usual. Concurrent edits require reopening the game.

Turn on **Pause if the gamepad on port 1 disconnects during solo play** to
pause on a new loss of that pad. Port 1 must be present and ports 2–4
empty in the game. An explicitly connected controller or a reserved
multiplayer seat still counts as present. Open **Controllers** to reconnect
or resume with the keyboard. The same missing pad won't pause play again.
The option is off by default. It leaves cards and controller assignments intact.

The standalone profile stores these choices in `setup.bin`. Version 1
uses the six bytes `P64SET`, a version byte, the expansion flag, four
connection codes (Auto, Connected, Empty) and four accessory codes (none,
Controller, Rumble). Flags are 0 or 1 and codes start at 0 in the order
listed. Versions 1 and 2 keep their explicit 4 or 8 MiB choices.
When all accessories are manual, explicit memory uses version 1 or, with
solo pause enabled, version 2 with one trailing byte set to 1. Auto memory
uses version 3 with expansion code 2 and a trailing solo pause byte (0 or 1).
Saving any Auto accessory writes version 4 using the same layout,
accessory code 4 for Auto and expansion code 0, 1 or 2. Older players
reject unknown versions and leave them untouched. The diagnostic report
lists `AutoPak` in `requested_paks` and concrete devices during play.
It uses null for Auto in `requested_memory_mib` and
reports the active session's concrete size and any declaration conflict.
Empty ports retain their accessory choice for later use. An
unreadable or incompatible record stays untouched and disables saving
defaults until restart. A competing edit requires reopening the player.
The pause overlay shows the active memory and whether the cartridge has an
ordinary save. Further automatic hardware selection remains under
[M4-01 / #34](https://github.com/boburning/pinch64/issues/34).
Pass `--profile <directory>` to isolate validation data. To evaluate the
unpublished v3.1 artwork privately, pass `--brand-dir <production/runtime>`.
The staged package is a local verification artifact. Release notices, any
official icons, installer and update evidence belong to
[M5-05 / #41](https://github.com/boburning/pinch64/issues/41).

To run the focused native workflow test, configure with
`-DPINCH64_QT_TESTS=ON`, build, and run
`ctest --test-dir target/qt -C Release --output-on-failure`. It uses a generated
libdragon IPL3 fixture with Pinch64-authored guest code, the real renderer and
normal QML controls. It checks the rendered response to a guest button,
focus and accessible actions, fullscreen and hide/show, save failure and
retry, and non-silent PCM delivery into SDL's disk sink. The audio recovery
test starts with an absent output directory, checks the warning and keyboard
focus, then creates the directory during Pause. The warning must clear with
no guest fields advanced and non-silent PCM must reach the sink after Resume.
Linux also checks for continued PCM while the Qt thread is blocked. On
Windows the disk sink holds an exclusive write handle, so the test reads
the samples after close.
The test uses an isolated save profile. The optional
[Qt player workflow](../../.github/workflows/qt-player.yml) runs it offscreen
with lavapipe on the hosted Ubuntu runner when the player or the crates it
links change. On Linux a developer can use
`QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software` for Qt-side software
presentation while the guest renderer still requires Vulkan. The software
scene graph retains resources on hide, so that run checks the restored view
and leaves destruction/recreation evidence to the native scene graph.
The workflow uses Qt Quick's in-process picker for synthetic accept and
cancel actions. Exercise the packaged platform picker through native UI.

Offscreen key events cannot exercise the X11 keymap. Check the installed
player on an isolated X11 display with both Return and keypad Enter.

* Hold the key on **Resume game** past several repeats. Stay paused until
  release, then resume once. Repeat with a brief switch to another window
  and back while holding the key. This time release must leave play paused.
* With repeat off and **Game setup** focused, suspend just the test player
  in a debugger. Use XTest to tap the key, wait 100 ms, then hold it down
  again. Resume event delivery. The first tap must have opened the panel
  while the second key is still down. Release to close it. Repeat with
  Ctrl held for the second press. This time the panel must stay open.
* Run Orca, or another AT-SPI screen reader, before you start the player.
  Qt then delivers copies of key events without X timestamps. Repeat the
  checks above. From Pause, open **Controllers…**, close it, then open
  **Paks…**, each with Return. Each tap must open its dialog. Switch to
  another window and back during play, then hold a game key. The game must
  respond. Hold a game key, switch away, release it in the other
  application and switch back. The key must not stay held.

For a development comparison with the reference CPU, configure a second
build tree with `-DPINCH64_QT_NATIVE_CPU=ON -DPINCH64_QT_TESTS=ON`. Build
and run the same workflow in that tree. This enables the experimental
native CPU for the session worker, including reference fallback. The guest
fixture runs two loops so the test can check that generated code retired
instructions and a previously compiled block ran again after **Restart
game**. Use disposable profiles for comparisons.
Ordinary builds leave the option off. Set it explicitly to `OFF` when
reusing a configured tree for the reference CPU.

The [Windows Qt check](../../.github/workflows/windows-qt.yml) runs on
changes to that workflow or its packaging inputs, on `qt-candidate-*` tags,
or via `gh workflow run windows-qt.yml --ref main`.
It builds with MSVC and runs the keyboard, unsupported setup, card creation
and cartridge-as-card refusal tests. It then moves the SDK, build and stage
aside and starts the player from the extracted ZIP with an isolated profile. It checks
the Home window, the loaded Qt Core, Quick and Windows platform DLL paths
and a clean close. This uses software Qt Quick on Windows Server 2025.
Gameplay with Vulkan, native file pickers, physical devices and release
packaging require separate verification.

### Window updates on Windows

The player and native workflow use [Qt's window update timer](https://github.com/qt/qtbase/blob/v6.12.1/src/gui/kernel/qplatformwindow.cpp#L784-L804)
by default on Windows. With Qt 6.12.1, [DXGI waits that repeatedly return
within one millisecond](https://github.com/qt/qtbase/blob/v6.12.1/src/gui/rhi/qdxgivsyncservice.cpp#L53-L70)
can leave a [window update pending](https://github.com/qt/qtbase/blob/v6.12.1/src/plugins/platforms/windows/qwindowswindow.cpp#L4109-L4152)
while the guest continues to play and save. Pinch64 sets
`QT_D3D_NO_VBLANK_THREAD=1` in its process before Qt starts if the variable
is unset. This leaves Qt's [D3D11 presentation interval](https://github.com/qt/qtbase/blob/v6.12.1/src/gui/rhi/qrhid3d11.cpp#L5417)
and guest timing unchanged.

If focus moves but controls or game pixels freeze, check that the window
is active and exposed. A resize or forced screenshot can conceal the stall.
Run the workflow with the variable unset first. To compare with Qt's DXGI
thread on the same display and D3D11 backend, run this from the repository
root with the Qt SDK's `bin` on `PATH`.

```powershell
cmake -E env QT_D3D_NO_VBLANK_THREAD=0 QT_LOGGING_RULES=qt.qpa.screen.updates.debug=true ctest --test-dir target/qt -C Release --verbose
```

CTest can omit Qt's debug messages. To check the default, set only the
logging rule and the two fixture variables printed by verbose CTest, then
run its workflow executable with `-o workflow.xml,xml` in a scratch directory.
Look for `QDxgiVSyncService disabled by environment` in the XML. Record
both outcomes with Qt version, display state and driver. Recheck the
[original failure](https://github.com/boburning/pinch64/issues/370#issuecomment-7680227644)
and visible gameplay when qualifying a new Qt patch. These checks alone
cannot establish sustained frame pacing.

## Edit and check QML

Use the tools from the same SDK as the configured player. Qt's CMake module
generates lint targets that load the project's imports and C++ type metadata.
From the repository root, using the configured build directory above:

```sh
cmake --build target/qt --config Release --target pinch64_qmllint
cmake --build target/qt --config Release --target pinch64_qmllint_json
```

The JSON report is `target/qt/pinch64_qmllint.json`. Inspect each file's
`success` and `warnings` fields as well as the command status. A successful
build of the JSON target can still report QML warnings. The first run can
build native prerequisites to generate QML type information. A warmed Ninja
build can repeat the lint without relinking the player.

For editor completion and navigation, select the SDK's `qmlls` executable and
use `--build-dir` with the absolute path to the configured build directory.
Build the lint target once so Qt writes its module metadata. Use
`--no-cmake-calls` if you want to control rebuilds yourself, and rerun the
CMake target after changing QML types exposed by C++. With Ninja or Makefiles,
configure with `-DCMAKE_EXPORT_COMPILE_COMMANDS=ON` and point clangd at the
same directory for C++ navigation and diagnostics. To preview formatting,
run the SDK's `qmlformat` on the edited file without `--inplace`.

These are local iteration checks. Run the native workflow for behavior that
depends on the player, renderer, or integration with Qt and SDL.
[Qt lint targets](https://doc.qt.io/qt-6/qt-add-qml-module.html#linting-qml-sources)
· [QML Language Server](https://doc.qt.io/qt-6/qtqml-tooling-qmlls.html)

### Check translatable text with a pseudolocale

Set `PINCH64_PSEUDO_LOCALE=long` before starting the player to replace every
`qsTr` and `tr` string with an accented copy about 40% longer, between
`⟦` and `⟧`. `PINCH64_PSEUDO_LOCALE=rtl` does the same with a right-to-left
mark and also reverses the layout direction. Apart from data such as game
names and paths, text without the markers skipped translation. Native file
and folder dialogs follow the system's language and stay left to right.

The `pseudoLocale` workflow case checks Home, Pause and the Controllers,
Paks, Game progress and Keyboard dialogs at the default and minimum window
sizes. It fails on untranslated text and on text that is truncated, wider
than its item or outside the window. It also checks that each dialog is
mirrored in right-to-left, and that file dialog patterns stay outside the
translatable text. Keep each pattern list out of `qsTr`, as in
`qsTr("N64 games") + " (*.z64 …)"`, so a translation can't break the filter.

A third row runs the same walk untranslated at double the application font,
which is how a system text-size setting reaches the player. Every row also
fails on a named control that leaves the window.

### Plural strings

Qt resolves a `%n` string's plural forms only from a compiled translation,
so the player embeds a plurals-only English one, `i18n/pinch64_en.ts`, and
installs it before any other translation. Write count-dependent text as
`qsTr("Left sticks moved on controllers %1.", "", count)` with the plural
English as the source, not as two strings picked by the count. Then build the
`update_translations` target, fill in both English forms in the `.ts` file
and commit it. The `pluralForms` workflow case fails on a plural string with
unfinished or identical forms, and checks that the player resolves each form.
The Linux Qt workflow also runs `update_translations` and fails if the
committed file changes, which catches a plural string missing from it.
Text that only labels a number, such as `Free blocks: %1`, needs no plural.

## Boundaries and qualification

Qt owns the window, native dialogs, keyboard focus and its scene graph.
`pinch64-sdl` provides keyboard bindings, gamepad and audio-device services. `pinch64-host`
provides guest-field pacing and save-file writes. Qt's thread owns SDL
event pumping and the audio stream lifetime. The session worker owns PCM rate
conversion and a bounded queue, and SDL's device callback consumes it without
a Qt timer. Playback stays available through Pause and closes when the game
returns successfully or fails to open. The next game opens the current default
device. The first guest field waits for that initial open attempt to finish.
If the output is unavailable, play can begin without sound. The windowed
status and the pause menu (also in fullscreen) suggest checking the system's
default output. The notice clears when the device opens. This can happen
while paused and does not confirm what a listener hears.
Once SDL's desktop services are running, the player retries failed audio
initialization once per second while the game stays open.
If a callback write fails or SDL reports loss of the last playback
endpoint, the player drops queued PCM and checks for a usable output once
per second while the game stays open. SDL handles migration between live
outputs. If PulseAudio retains a removed output alongside other sinks,
the player allows one second for migration before reconnecting. On Linux,
failed playback opens retry driver selection so an empty PipeWire server
or unusable ALSA fallback cannot prevent recovery when PulseAudio returns.
If the native PipeWire connection breaks, the player releases the
disconnected devices and retries playback. A temporary gap in requests
alone does not restart audio.

An open device may stop requesting audio or take time to start. The
player keeps the newest 250 ms of converted output when the queue fills.
If at least 50 ms of output overflows without a positive pull, the next
pull skips older audio, keeping the actual request plus up to 100 ms in
reserve. This gives the worker extra time to catch up if several pulls
arrive together. Normal rate steering still targets 50 ms. Audio already
submitted to SDL or the device can still play.

The worker also owns the shared cartridge session, host pacing,
renderer and ordinary cartridge save.
It accepts a single pending operation and publishes completion at a session
boundary. A save failure keeps the session open for retry. The first profile
layout stores ordinary save bytes under `saves/<canonical-image-sha256>.sav`.
On Unix, before creating a cartridge save, clock file or card, the player
flushes the profile directory to record the `saves` or `paks` entry. It then
flushes the file before publication and the media directory afterwards.
This check starts at the profile. It does not cover the profile’s own entry
in its parent directory or guarantee survival of device failure.
This early layout is subject to M4-03's protection and compatibility work
before public release.

A cartridge with a Joybus clock (an ED header that declares one, or the
Dōbutsu no Mori board) keeps it in `saves/<canonical-image-sha256>.rtc`,
the 32-byte ares `save.rtc` layout, locked by its own `.rtc.lock` (see
[ARCHITECTURE](../../docs/ARCHITECTURE.md#cartridge-si-eeprom-and-controller-pak)).
Without that file the clock starts at the host's local time. A written
clock counts on by the wall time since its write, unless the game stopped
it. The player writes the file after the first field when none exists,
whenever the game changes the clock's control or block 1, and when the
session ends, so its time is current for the next launch; earlier versions
go to `saves/<canonical-image-sha256>.rtc.previous/` like other saves. A
time the game sets without changing those blocks is kept only at the
session end. If the file changed outside Pinch64 or cannot be written, the
player keeps it. It tries again on every field while the game's clock
settings differ from the file, and when the session ends. Until a write
succeeds, Pause names the clock file, or "Cartridge clock" for a failed
write, and diagnostics list `cartridge_clock` under `save_failures`. A
failure of the final write when the session ends is reported only on
standard error. A clock problem never blocks playing, ending or changing
Paks: only the clock's state since the last successful write is at risk. A
file of another length is left untouched; the clock starts at local time
and is not saved. An unreadable clock path refuses to open the game, as
for the save. Explicit copies do not include it yet.

Open stops before mounting cards if the selected image has an existing
save but no detected cartridge save hardware, or if its save has the wrong
length. The message identifies the file, including for a game inside a ZIP.
Close other sessions and keep the original file. Try the build that wrote it
with a copy of the profile. If the game has detected save hardware and
the file is shorter than expected, leave it in place. Use **Game setup →
Import cartridge save…** with a verified export or retained generation.
If the file is larger than expected, move it somewhere safe before
importing. To start fresh, move both the file and any matching
`.sav.previous` folder outside the profile first.
The raw format cannot distinguish different boards with the same capacity.

Pause shows the selected cartridge save device and capacity. A game can
declare its own board in the homebrew header. A header hint uses the older
game code and revision lookup and does not establish an exact title match.
A wrong-size message gives the expected byte count for that device. The
diagnostic report includes the selected device, capacity in bytes and
source in `session.save_board` during play and on size refusal. This
describes the expected hardware even when no save could be mounted.
Neither the path nor the image digest is included.

Some games send another EEPROM write while the cartridge is still
programming. If the cartridge rejects a write, Pause shows a reminder to
keep an earlier backup and check progress after reopening. The game can
retry, so this does not establish that progress was lost. It is separate
from a failure to write a profile file and does not block ending the
session. A write still in progress has its own exit protection.

For homebrew that expects back-to-back writes, choose **Game setup →
Open buffered…** and select a game or a ZIP member. The game
must declare 4 or 16 Kbit EEPROM in its homebrew header. The player starts
paused before the first field. Use **Copy saves…** before resuming to keep
the original progress. Both modes use the same save file. Switching modes
cannot repair an incomplete save.

Buffered mode completes accepted writes at the SI read reply without the
usual programming delay. It stays active through Restart game until you end
the session. Ordinary opens, including **Open paused…**, keep the cartridge
programming delay.

For a running, paused or interrupted EEPROM game, the diagnostic report
includes `session.eeprom_activity`. It counts writes that started
programming (`writes_accepted`), writes rejected during programming
(`writes_busy`) and reads answered with erased bytes during programming
(`reads_busy`). Counts start at zero on open or Restart game. Loading a
temporary state does not rewind them. The report adds `"buffered": true`
only for a buffered session.

The current graphics path starts the existing Vulkan renderer on the session
worker. The synchronized CPU scanout moves into a latest-frame handoff. Qt
copies those bytes into its own image memory and uploads the image into the
scene graph as needed. Publication queues a coalesced GUI wake to read the
latest frame. The GUI poll still pumps SDL device events and observes session
status. The view presents the N64 4:3 display aperture with black gutters. A VI scanout can
contain only one field's rows and need not have 4:3 sample dimensions. A Qt
scene-graph recreation can upload the retained frame without changing guest
or renderer state. This path includes GPU readback and the Qt-owned image copy. Vulkan image
sharing would need qualified shared device and queue ownership, producer and
consumer synchronization, and a tested per-surface lifecycle.

On Home and in the pause menu, use Tab or Shift+Tab to focus an action.
Press and release Space or Enter to activate it. Moving focus cancels a
held Enter. In gameplay, Enter is the default Start button.
Use `Esc` to pause or resume and `F11` to toggle fullscreen. The pause overlay
offers Resume, Fullscreen and End session above the keyboard reference. The
gamepad on controller port 1 can use Back to pause or resume, the D-pad to
move between actions, and the bottom face button to activate the focused
action. A menu button held when play resumes must be released before it
can affect gameplay. Qt clears held gameplay input on loss of focus and
waits for window activation before restoring gameplay focus after the
chooser. On X11 this includes brief switches away and back within Qt's
focus delay. A key released in another application needs a fresh press
in the game window. The
[SDL diagnostic](../../crates/pinch64-desktop/README.md#agent-control) owns its
existing agent endpoint. See the [evidence and limits](../../docs/TESTING.md#frontend-integration-qualification)
for the Qt controls, packaging and platform scope.

By default on all four ports, the player ignores a circular resting zone
of 12 signed stick units (about 9% of travel) to suppress small pad drift.
Beyond it, travel scales linearly to radius 85. A full cardinal reaches 85
and a full diagonal reaches about 60 on each axis. A keyboard direction
overrides that axis at full travel, with the same circular limit after
combining directions. Releasing the stick to the resting zone yields zero.
The controller chooser still detects a half tilt on the raw sample. SDL
diagnostic inputs, recordings and direct-load libretro diagnostics retain
their original values. Libretro cartridge gameplay uses the same default
range with a [choice of dead zone](../../crates/pinch64-libretro/README.md#left-stick-dead-zone)
after the frontend processes RetroPad input.

The range follows [libdragon’s documented approximate reach for an OEM stick
in good condition](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/include/joypad.h#L242-L275).
The [SDK’s smaller recommended game input ranges](https://ultra64.ca/files/documentation/online-manuals/man/n64man/os/osContGetReadData.html)
describe what games can expect to use. The circular gate and resting zone are
player defaults. Exact gate geometry, individual device calibration and
hardware origin reset require separate qualification.

If gamepad 1 disconnects, you can recover it without a keyboard. With the
game or Pause in focus, hold Back on the unassigned gamepad and press
the bottom face button. Release both before continuing. This identifies
the pad for port 1 even if another player reconnected first. A seat you
explicitly chose under **Reconnect** takes priority. For other seats or
a pad without Back, use **Controllers…** in Pause.

Open **Controllers…** in Pause to see all four current assignments. Tilt a
gamepad's left stick to see which controller it drives. Choose **Select**
on a gamepad, then **Move here** on an unused Auto or Connected port.
For two players sharing a keyboard and one gamepad, move the gamepad to
controller 2. The keyboard stays on controller 1. Use Esc to pause and the
keyboard or pointer for menus when controller 1 has no gamepad.

Choose **Swap here** on a second gamepad to exchange their ports. Paks
and button settings stay with their ports. Moves and swaps apply to the
current connections. A disconnected seat stays reserved for **Reconnect**.
To fill that seat with a gamepad already assigned elsewhere, choose
**Select** on that gamepad and **Replace** on the disconnected controller.
This leaves the original port without that pad. Its Pak stays with the port.
If a device connects or disconnects during selection, choose again.

In Pause, open **Gamepad controls…** and choose a controller. If a connected
gamepad drifts, let its left stick settle and choose **Capture left stick
center**. This takes a single reading. A tilt beyond 24 signed units on
either axis is rejected without changing an existing correction. Each
side of the captured center scales to full travel before the port settings
apply. The correction follows the gamepad when moved or swapped and ends
on disconnect, SDL remapping or game exit. Even two identical devices
must be centered separately after reconnecting. **Clear left stick center
correction** removes just that correction.

If full tilt is hard to reach in some directions, choose **Measure left
stick travel…**. Slowly trace the outside edge in a full circle, then
apply. Each direction must reach at least 64 signed units from raw zero.
If prompted, move farther in the named directions and apply again.
Cancel keeps the last applied measurement. Each axis scales separately
from rest to the measured limits and clamps beyond them. Travel follows
the same connection as center, and you can clear either independently.

The dead zone and travel settings stay with the port. Press the dead zone button to cycle through 0%, 9% (default) and 19%. Increase it
if the character moves at rest. If the stick cannot reach full tilt,
reduce the travel threshold from 100% to 87% or 75%. These rounded
percentages correspond to radii 0/12/24 and 127/111/95 in signed stick
units. The guest maximum stays at 85. Restoring these defaults leaves button choices
and both connection corrections intact.

The profile stores these choices separately in `sticks.bin` with the
six bytes `P64STK`, version byte 1 and four dead zone / full travel
byte pairs in port order. Invalid or unknown records use defaults with
a warning and remain untouched. Close the player and move the file aside
to start over. Each edit checks for external changes before replacement.

In Pause, open **Gamepad controls…** to set the digital controls for each
port. Choose an action and a physical input. Assigning an input already
in use swaps the two actions. The four right-stick directions, triggers,
face buttons, D-pad, shoulders and Start are available. The left stick
still drives movement. Menu actions keep their standard positions.

Button settings follow the controller port when gamepads move or reconnect.
They apply on resume and persist across launches in the profile’s
`gamepads.bin`. Resetting one port leaves the others intact. If the file
is invalid, the player uses defaults and leaves the file in place. A stale
editor cannot replace changes from another window.

In Pause, choose **Keyboard…** to change controller 1’s keys. Select a
control, then press a letter, digit, arrow, Space or Enter without modifiers.
Escape cancels capture. Choosing a key already in use swaps the two bindings.
**Reset all keys** restores the complete default layout. The Pause reference
shows the current assignments. Changes apply on resume and persist across
games and restarts in the profile’s `keyboard.bin`. If that file cannot be
read at startup, the player uses defaults and reports the problem in the
keyboard editor. A failed replacement leaves the current bindings in effect. If the file was replaced but directory sync failed, the editor reports that the active change still needs confirmation.

Open **Game progress…** in Pause to save or load one temporary state for the
current session. It is stored in memory and clears when the session ends.
The first save is immediate. To replace it, choose **Replace temporary
state…** and confirm **Replace state**. Cancel keeps the previous point.
The load stays paused and refuses to replace changed or uncommitted cartridge
or Controller Pak progress. Even with identical save bytes, a load is
blocked if it would discard, introduce or change an EEPROM write or a
FlashRAM program or erase operation already accepted by the cartridge.
A load also needs the same cartridge clock control and block 1. The
clock's time goes back with the state, and the clock file keeps that time
when the session ends.
Resume to let a live operation finish. Save a new temporary state to keep
the resulting progress. This check starts when the save device accepts the
operation. Earlier bus transfers and command setup rewind with gameplay.

If graphics stop during a load, use **Recover current game** when
offered to rebuild the live session before attempting another load.

If you close the window or choose **End session** while the cartridge
is programming EEPROM or programming or erasing FlashRAM, the player
stops at a guest boundary and keeps the session open. Choose **Resume game**
to let the write finish. If the game stopped, or you choose to leave anyway,
**End session…** asks before discarding the unfinished operation. Closing
the window again cannot confirm it. Copies include only completed writes.
Restarting during a write also warns that the operation will be lost.
When SDL delivers a quit request, the player asks the window to close
with the same progress checks. On Linux this includes SIGINT and SIGTERM
when SDL handles those signals. A blocked save can keep the player open
for recovery. Forced termination cannot finish guest programming.

Choose **Restart game…** in **Game progress…** to start over using the
mounted game without reopening its file. Confirming discards unsaved play
and keeps cartridge saves, mounted Paks and the temporary state. The game
stays paused until you resume. If a save is blocked, resolve it before
restarting. If graphics cannot start after restart, end the session and
open the game again.

In **Game setup**, choose how each of the four ports appears to the game.
**Auto** uses the keyboard on port 1 and assigned gamepads on any port.
**Connected** keeps a controller present with neutral input when no source
is available. **Empty** hides the controller and accessory from the game,
even on port 1. Menu controls still work.

For each accessory slot choose Auto, No accessory, Controller Pak or
Rumble Pak. Accessory Auto uses the game recommendation shown under
**Next launch of this game**. These choices apply to games opened in this
window. Accessories stay with their ports when pads change. A connection
set to Auto reserves a selected Controller Pak even without a gamepad.
Empty remembers the choice without opening the card. A Rumble Pak vibrates the assigned gamepad when the game starts
its motor and the gamepad supports vibration. Pause, focus loss and End
session stop vibration. Each numbered card is shared across games
within the profile and has one writer at a time.

**Free64Doom v0.23** and **Doom 64 (US revision 0)** save on controller 1.
With that controller available and its accessory on **Auto**, open the game.
The player creates a formatted card for this game on first use and opens
the same card on later launches. Pause shows **This game’s card**. It
uses none of the four numbered slots. After removal, use **Paks → Insert
this game’s card** on controller 1 to reconnect the original card without
losing your temporary state. A saved manual assignment still takes
precedence over the profile default.

In **Doom 64**, start a new game and choose **Yes** to create a two-page
note. Save a password after finishing a level. To load a saved password,
choose **Options → Password**, select the entry and press **C-Left** and
**C-Right** together (**J** and **L** on the default keyboard). On a gamepad,
use **Gamepad controls…** in Pause to assign the two directions to separate
buttons. The same pair saves to the highlighted slot after a level.

Auto checks the card before play because Doom 64
can change a damaged card before asking for input. It also checks for
duplicate Doom 64 notes or a matching note with an unexpected size.
The [exact note key](../../docs/HARDWARE_RESEARCH.md#doom-64-us-revision-0)
allows unrelated notes to coexist. A full card can still load a save.

In **Free64Doom**, use **Save Game**.

**Already saved on a numbered card?** Auto does not search or migrate
those saves. Choose **Open paused… → Paks…**, remove the current Pak
from controller 1 and insert your dedicated numbered card before resuming.
Avoid using a card shared with other games. At startup Free64Doom can format
a card it considers invalid, even if it contains data. Saving can replace
the first note whose name begins with `FREEDOOM`, including longer names.
[Startup code](https://github.com/RetroGamer02/free64doom/blob/v0.23/src/i_main.c#L64-L79) · [Save observations](../../docs/HARDWARE_RESEARCH.md#free64doom-v023)

If a numbered card on controller 1 contains data and fails the startup
checks for either release, the player pauses before the game runs. In
Free64Doom it also pauses if a note starts with `FREEDOOM` but has a longer
name, an extension or a different game or company code. The player checks all such notes
because it cannot tell which ones the game will read. Both warnings apply to saved
defaults. Choose **Copy saves…** for a backup, then
**Paks… → Remove Pak** to play without that card. To proceed with the
card still inserted, choose **Review card warning… → Resume and risk
erasing saves**. Escape and gamepad Back leave the game paused while
the warning applies. The player checks the card at startup, after restart
and when you insert it during a pause. It cannot verify individual saves
or prevent changes once you choose to resume.

Keep the profile’s `paks/<game SHA-256>.mpk` together with its matching
`.owner` file. The name uses the normalized game image. The owner file
records the game and the card ID. Auto stops if it cannot verify the pair,
including after an interrupted creation, or if only previous saves remain.
Close any other session using the card. Keep a backup of the entire folder
before restoring a matching pair. If the owner file changes during play,
restore that original file before retrying or use **Copy saves and end**.
If only the active card is missing, use **Restore previous card…**
to select a verified generation in its original `.mpk.previous` folder.
If the player restores this game’s card, reopen with Auto. **Import card to free slot…**
puts an exported card into a free numbered slot. To return a verified export to its original
card, occupied or missing, use **Restore previous card…**. Whenever import
reports a card number, choose **No accessory** in Game setup and open
paused to insert that card. Check the contents before letting the game
write to it.

For a game that expects an initialized card, choose **Game setup → Create card**
and select Controller Pak on the matching port before opening the game.
If a game is already open, choose **Pause → Paks → Create card**.
The player shows the number of the new, formatted card. Use **Insert card**
with that number on an empty Pak slot. Some games check only at boot.
In that case, save the assignment for the next launch and reopen the game.
Creation uses the first unused, unlocked slot and never replaces an existing file,
even a blank or damaged one. It requires the same storage support as import.
It does not change controller assignments. A new one-bank card has 123 free
blocks, 16 free notes and a random 64-bit serial stored in its ID copies.
Keep the original card for replay. Creating another gives it a new identity.

Selecting a missing card directly gives the game a blank card to initialize
only if there is no matching `.mpk.previous` folder. Each numbered card uses `paks/controller-N.mpk` (N = 1–4) under the
profile. The player requires regular files for cartridge saves, cards and
their locks, so a link cannot redirect a write to other progress. The progress
panel shows when the card is attached.

To start a game with a recovered card on a different port, choose
**Game setup → Open paused…**, then **Paks…**. For example, if an import
created card 2 and the game checks controller 1 at startup, remove card 2
from its current port if mounted. Remove any Pak from controller 1 and
insert card 2 there. Check the card number before you resume. The game
has yet to run, so you can make all these changes in one pause.

To change a Pak during play, open **Paks…** in Pause. Remove the current
Pak, resume so the game can see the empty slot, then pause again to insert
the next one. Choose any free card by number. For example, removing card 1
from controller 1 lets you insert it on controller 4. Saves and copies still
use `controller-1.mpk`. If the game is communicating with the controller,
choose **Resume until idle** to play until the next idle controller boundary
or for up to 60 field steps (about one second of normal NTSC play). You can
still pause sooner. Open **Paks** again to retry. The player never queues
a swap. Resolve save errors before changing Paks.

Swaps last for this session. To keep a different numbered card on this
port for this game, choose **Use card N next launch** after inserting it.
The card needs a saved 32 KiB file in the profile. This remembers the
slot, so replacing the file changes what the game sees. To clear the choice,
click **Card N** for this port in **Controllers… → Next launch of this game**.
Home overrides still take priority. A plain Controller Pak selection uses
the card with the same number as its port.

If a saved change would put one card on two controllers, Pause names
the card and both controllers. In **Controllers…**, change one accessory
or set an unused port to Empty. You can finish a swap in several steps.
The check uses the current window’s Home overrides and leaves the running
game alone. It does not check whether a card file will still be available.

If two active ports request one card or an explicitly chosen card is missing,
the game won’t start. Restore the missing file or choose **No accessory** for the
affected port on Home. Open paused, correct the choices in **Controllers…**,
then return Home and clear the overrides before reopening.

The Paks panel shows free blocks and note slots on an installed card
when its standard one-bank directory and allocation tables agree. A game
needs both a slot and enough blocks to create a note. Check the displayed
name, game code and block count to identify a note before swapping cards.
**Next note** cycles through the other entries on that card. Names show
the Latin subset of the Pak alphabet with a replacement character for
unsupported symbols. Game codes outside A–Z and 0–9 appear in hex.
Some homebrew notes have a zero game code. The player can show their
names and `00000000` when the [libdragon writer](https://github.com/DragonMinded/libdragon/blob/07f1977bbb66a8f61d949983342c27915932d5a5/src/joybus/mempak.c#L941-L952)
layout and allocation checks pass. Free space stays unknown because another
reader may interpret these slots differently. A listed note does not
guarantee that a game can reload it. Blank means the entire card is zero.
If free space is unknown, the card may use another
layout or the game may still be updating it. Use **Copy saves…** before
letting a game format a card. The panel reads the current session's
bytes without changing them or checking the contents of individual saves.

A temporary state needs the same cards and Pak types on the same ports, with unchanged bytes to load.

Choose **Game setup → Restore previous card…** to review a backup and
return it to its original card. If that card is busy, wait for the other
session to end and retry.

**Import card to free slot…** immediately copies a raw 32 KiB Controller Pak.
When you select a copy from the original card’s history in this profile,
Import tries that missing card first. A dedicated
card also needs the original owner binding, matching card ID and a format
that Auto can mount. If these checks fail or the original slot is busy or
occupied, Import can use a free numbered slot instead. Check the result
before playing. It identifies either the game’s own card or a card number.

Use a closed, stable
source such as a card from a completed recovery copy. The player copies
the bytes exactly, including unformatted or damaged data. It does not
validate individual notes or convert combined save files. The source and
existing cards stay untouched. The message identifies the new card.
A 32 KiB cartridge save can be the same size as a card. The player
refuses files named `<game SHA-256>.sav` and files in a
`<game SHA-256>.sav.previous` folder as cards. Use **Import cartridge save…**
for a cartridge recovery copy. Keep original names and folders so the
player can identify the media and check recovery copies.
If the restored card is already assigned, reopen the game without changing
ports. Assigning the same card to a second connected controller will block
the game from opening. To assign a card, choose **Open paused…**, then
**Paks**.
Import needs hard link support in the profile directory. On Unix the
player also checks directory synchronization after publishing the card.

To back up progress before a game can change it, choose **Game setup →
Open paused…** on Home. Select the game or a game inside a ZIP. The
player mounts the usual cartridge save and configured cards and opens
Pause before the first field. Choose **Copy saves…**, verify the copy,
then choose **Resume game** to start play. This choice applies only to
that open. A game can update progress during startup, before a manual
pause takes effect.

In Pause, **Copy saves…** writes a separate copy of the current cartridge
save and all installed Controller Paks to a local folder you choose. Cards
can contain saves from other games. It also works when a profile write is
blocked. A copy does not clear the error or change your active files.
The new `Pinch64-copy-N` folder uses the original raw profile filenames.
Keep the entire folder together. After flushing every save and comparing
the files with the live bytes, the player writes, flushes and reads back
`complete.sha256`. Import checks the selected file against this receipt.
A missing sibling save does not block recovery of another one.
A card inside a `Pinch64-copy-` folder needs a completion receipt. Moving
a card out of its folder can remove that protection because standalone
raw cards have no receipt.

The Qt player owns this ASCII format. Each line ends in LF. The first
line is `Pinch64 copy 2`, followed by one line per file with its lowercase
SHA-256, two spaces and the original filename. The cartridge comes first
if present, then cards in port order. The final line is `end`. Readers reject
unknown versions, ambiguous receipts and incomplete lines. Older builds
require an empty `complete` file for cartridge recovery. Use a current
build for new copies and never add a marker by hand.
Keep earlier copies and ignore incomplete folders after a failed attempt.
Temporary states and game images are excluded.

When Qt replaces an existing cartridge save or Controller Pak with changed
bytes, it keeps the preceding raw file in a folder beside the active file.
For example, look in `paks/controller-1.mpk.previous/` for card 1 or in
`saves/<canonical-image-sha256>.sav.previous/` for a game. Reserve these
folders for the player. After two different replacements you normally have two
`pinch64-<sha256>.raw` files, each named for the SHA-256 of its contents.
The second copy can help if a game writes damaged progress and changes
it again on the next launch. Within a session the player keeps the two
most recent distinct outgoing files.

For an existing cartridge save or Controller Pak, the player also keeps
the version it read when you opened the game or inserted the card. A game
can rewrite a score table in several blocks or delete a note before writing
its replacement. The two most recent copies could both be from the middle
of that operation. The extra copy uses the same digest naming and appears
only when the file changes. If the active file disappears during play,
the next changed save keeps the last confirmed bytes before recreating
the file. A new slot has no previous file to keep. Opening the game again
or reinserting a card starts a new rotation from the file then on disk.

After reopening, the first replacement keeps the outgoing file and prefers
the most recently modified verified copy it finds.
Reused copies keep their original modification times. Times can be tied or misleading. A matching digest does
not mean the game can load the data. Make a separate copy before play
if you need to keep a particular version.

Rotation can temporarily need space for the active file, its replacement
and four recovery copies for each cartridge save or Controller Pak.
After an interrupted save or failed cleanup, you may see extra copies.
Only complete files matching their digest are recovery candidates. A copy
identical to the active file may come from an interrupted replacement.
The player only loads the active file. If a cartridge save or numbered
card is missing but its `.previous` folder remains, the player refuses
to start with blank media or insert that card. New cards and unrelated
card imports skip that slot. Importing a verified copy from
that slot’s own folder tries it before any lower-numbered free slot.
Check the card number after import. To start fresh instead, close the
player and move the entire recovery folder somewhere safe first.

Before recovery, end sessions using the same progress. For longer retention,
back up the active file and its entire `.previous` folder. Keep the original
folder and file names. For a cartridge, use **Import cartridge save…** as described below.
Use **Game setup → Restore previous card…** to return a previous version
or verified export to its original card, even if the active file is missing.
If that card is busy, Restore stops without using another slot.
**Import card to free slot…** can put a copy in a different free numbered slot.

- For a previous version, open the card’s `.mpk.previous` folder in this
  profile’s `paks` folder and select a `pinch64-*.raw` file. For example,
  use `controller-2.mpk.previous` for card 2. The player checks the folder,
  file size and SHA-256 in the filename.
- For **Copy saves** or **Copy saves and end**, open the `Pinch64-copy-N`
  folder and select the original `.mpk` file. Keep `complete.sha256`
  beside it. The player verifies the card using this receipt and checks
  the entire receipt again when you confirm. Older copies with an empty
  `complete` marker can only be imported into a free slot. A numbered
  filename identifies the slot, so check that this profile uses that
  slot for the card you want to replace.

Review the card and both paths. For a verified dedicated card, the player
shows the game and release when it recognizes the exact image digest
(currently Free64Doom v0.23 and Doom 64 US revision 0). Other dedicated
cards show **Game card**.
A numbered card can hold several games and is identified by slot.
**Cancel** leaves the card untouched.
**Restore whole card** replaces every game’s data on the card. A numbered
card is restored byte for byte, even if the selected copy is damaged.
If the stored numbered card is shorter than 32 KiB, the confirmation
identifies it as incomplete. Pinch64 keeps the remaining bytes in the
card’s history folder before replacing it. That short file cannot be
mounted or selected as a whole card. Larger files still block restoration.

For a dedicated game card, both versions must match the existing owner.
Choose a copy that passes the automatic mount checks. If Doom 64 stopped
after allocating its two-page note but before marking it written, you can
restore an earlier copy over that unfinished card. Both allocation tables
must still be intact and identical. You cannot start a game with the
unfinished copy or select it for restoration.

The player retains the selected copy
in place and any displaced bytes in the card’s history folder. Later saves rotate
that history. Controller assignments stay in place, even with all four
slots full. If a writer is busy or either file changed, end other sessions
and select the copy again.

For **This game’s card**, keep the matching `.owner` file in place. For
a missing card, choose **Restore previous card…** and select a recovery
file in this profile’s `paks/<game SHA-256>.mpk.previous/` folder.
If the active card is missing, the player can restore the original card
even when all four numbered slots are full. It checks the game digest,
card ID and card format under the game card lock. After restoration,
reopen with controller 1 set to Auto. If you used **Import card to free slot…** and
the message names a numbered card, the dedicated card was unchanged. Follow the
numbered card instructions above to use that copy.

Restoring a card affects every game on it. Keep separate copies for longer history or
before starting a game that might format a card.

Save errors and conflicts stay visible during fullscreen play. Pause to
see which cartridge save or card needs help. Free space on the profile
drive if it is full. If a replacement could not be confirmed, the new
file may already be visible. Keep the drive
connected and use **Copy saves…** on another drive to protect live progress.
Other installed media can still save. The player retries during play and
when ending the session.

If **End session** fails to save, **Copy saves and end…** lets you keep
current progress elsewhere. Choose a trusted local folder and confirm
**Copy and end**. The player makes a fresh copy even if you already
exported one. Cancellation or failure leaves the session open. Success
ends the session without retrying the profile write. Home shows the new
folder number. Keep that folder safe. Opening the game again still uses
the profile files. To recover an exported card in its original slot, use
**Game setup → Restore previous card…**. A verified export can also restore
a missing file there, even with no other slots free. Check the missing
card’s path before confirming. If a card appears there in the meantime,
the restore stops. A dedicated card still needs its original binding.
Recover the cartridge separately.
This action does not preserve temporary states.

To bring a cartridge save back, end all sessions using the game.
On Home, choose **Game setup → Import cartridge save…**. Select the original
`.sav` from a completed copy or the `.raw` in the saved
`<canonical-image-sha256>.sav.previous` folder. Then select the matching
game. For a ZIP with several games, choose the exact entry. The player
stays on Home. Open the game normally after a successful import. Import
cards separately.

The same action imports a save from Mupen64Plus or a frontend built on
it, such as RMG, or from Project64: select its `.eep`, `.sra` or `.fla`.
Project64 writes only what the game saved, so its files can be shorter;
the player reads the rest as erased, as Project64 does. From RetroArch's
Mupen64Plus-Next or ParaLLEl-N64 core, select the `.srm`. The player
converts the file for the chosen game and checks that it holds that
game's save type and size. It refuses a file for another save type, and
a 4 Kbit game's `.eep` whose second half is not erased. It does not need
a receipt and cannot tell which game wrote the file, so choose the game
it came from. The selected file stays unchanged. Import a Project64
`<game>_Cont_<N>.mpk`, which holds one card, with **Import card to free
slot…**. The same action takes a Mupen64Plus `.mpk` or a RetroArch
`.srm`, which hold a card for each controller. It copies each card with
saves to its own free slot and names the controller it came from. Blank
cards, and formatted cards with no notes, stay out.

To continue in another emulator, pause and choose **Export for
Mupen64Plus…**, **Export for Project64…** or **Export for RetroArch…**.
Each export writes the current cartridge save and the Controller Paks in
use to a new `Pinch64-for-<emulator>-N` folder in that emulator's layout:
`.eep`, `.sra` or `.fla` plus a four-card `.mpk` for Mupen64Plus or RMG,
the same files with one `<game>_Cont_<N>.mpk` per controller for
Project64, or one `.srm` for RetroArch's Mupen64Plus-Next or
ParaLLEl-N64 core. Files take the name in the cartridge header. Rename
them to the names your emulator uses for the game if they differ.
Mupen64Plus has no place for a banked SRAM board, so that export fails
and says so. The profile saves stay unchanged.

Import checks the expected size and canonical game digest. For a completed
copy it checks the save filename and completion receipt. Older copies with
an empty `complete` marker still work but cannot detect changed contents
or a save renamed for a different game. For a previous generation the
player checks the enclosing folder name and the SHA-256 of the save
bytes against the raw filename. Use trusted copies. Checksums detect
accidental changes but cannot authenticate a file or its origin.

If the destination is missing, **Import save** creates the save as soon
as you choose the matching game or ZIP entry. If the destination contains
a regular save of the expected size, **Replace cartridge save?** shows the
game, selected copy and stored save path. Check which progress you want.
The digest in the path identifies the game. It cannot tell which copy
has better progress. Choose **Cancel** to leave both files alone, or
**Replace cartridge save** to keep the selected file and restore its bytes.
The player retains different displaced bytes in the save’s `.previous`
folder before replacing the stored file. Later saves can remove that copy.
To keep both versions, cancel the replacement. Use **Open paused…** for
the game, then **Copy saves…** to a separate folder. Check that the copy
finished, end the session and import your original selection again.
If you imported a `.raw` from history, use **Open paused…** and **Copy
saves…** again before playing. Check the new copy. Otherwise later saves
can remove the history file you selected, too.

If the stored save is shorter than expected, including zero bytes, use
a completed copy with `complete.sha256` or a retained generation.
The confirmation identifies the incomplete save. Pinch64 preserves
its remaining bytes in the history folder before replacement. You can
keep those bytes for investigation, but they cannot be loaded as a full
save. A folder, an oversized file or an older empty completion marker
paired with a short destination still blocks replacement.

In the confirmation, check the game or card at the top. Use Up and Down
to review the warning and both paths before replacing progress. On a controller,
use D-pad Left and Right to choose an action and Back to cancel. If you
close during an import and the write fails or cannot be confirmed, the
player stays open to report the problem.

The player checks the game again, including the chosen ZIP entry, and
checks both saves and the copy receipt if present under the writer locks.
If a file changed, review the files and select the copy and game again.
If another session owns the save, end it and retry the import.
Creating a missing save requires hard link support just like card import.
Replacing an existing save uses the ordinary save writer. Keep the copy if storage
confirmation fails and check the profile before playing.

If another program replaces a cartridge save or card while you play, Pinch64
checks the existing file against its last known bytes before writing changed
progress. When you end a session or close the window, it also checks the
cartridge save and mounted cards that had files on disk, even if the game
has made no further changes. A conflict keeps the game open. While paused,
move the listed files to a safe location outside the profile, then choose
**Retry save and end session** or resume to retry. If the save is still
blocked, keyboard focus stays on **Retry save and end session** after you
choose it. A missing destination can be recreated. Other cards can still
save. The file list stays out of diagnostic reports.

Use a local profile. Pinch64 coordinates its own writers with advisory locks.
On Linux, if the SDL desktop names the same save or card, both players
lock the destination during comparison and publication. A first write or
import briefly locks the directory. On Windows both players reserve
`.pinch64-publish.lock` in that directory during each publication, including
imports. Windows removes it on close. If the name remains occupied after
all sessions exit, move it aside. If another writer is busy, leave the
game open for retry. Wait for both players to stop writing before moving
files. Keep profile directories and links stable and leave lock and staging
names to the players.
An external edit during the check and replacement can still race the writer.
Keep cloud sync and external save editors idle during play.

In Pause or after an open or recovery failure on Home, **Diagnostics…** previews a
report before you choose a new `.json` file. The JSON includes the executable
hash, Qt and renderer information, and the current session or failure
category. It omits game names, private paths, and game and save bytes.
The first report computes the executable SHA-256 for the session. On Linux
it reads the running executable through `/proc/self/exe`, even after an
update replaces the player on disk. If the first read fails, the hash stays
`null` until the player restarts.
When a guest renderer is attached, `backend.guest_vulkan` identifies its
device type, numeric vendor, device and driver IDs, raw Vulkan API and driver
versions, and whether RDRAM is imported or mirrored. This is independent of
Qt’s window graphics API. The player omits this object at Home and while
waiting for renderer recovery. It never exports device or driver name strings.

Only builds with the experimental CPU enabled include `session.native_cpu`.
Compare `native_retired` and `reference_retired` for generated and fallback
instructions. `entries` includes calls that exit before committing an
instruction (`zero_retirement_entries`). `compiled_regions`, `compiled_bytes`
and `compilation_ns` measure compilation, which is part of worker time.
After **Restart game** or a successful temporary state load, `reused_blocks`
counts distinct blocks from the previous timeline that have retired
instructions on the current one. `reused_retired`
counts those instructions as a subset of `native_retired`. Reusing code
does not add to compilation totals. Only the current game can keep
[productive blocks](../../docs/EXECUTION_STRATEGY.md#pinch64-architectural-assessment)
in memory. Loading a state still checks the restored instruction view
before running a retained block. Returning Home drops the code cache.
These totals start over on a new session, restart or successful state load.
Pausing, canceling a restart or refusing a load preserves them.

At Home, a failed **Restore previous card…** or **Import cartridge save…**
reports `outcome: error` and identifies the medium in `session.recovery_target`
(`controller_pak` or `cartridge`). The failure category is `recovery_invalid_copy`,
`recovery_occupied`, `recovery_storage`, `recovery_in_use`, `recovery_changed`
or `recovery_unconfirmed`. In the last case the restored bytes may already be
visible. Keep the original copy until you have verified the result. The report
omits the selected file, destination and game name.

When several saves need attention, the report keeps one primary
`failure_category`. During a game, `session.save_failures` lists each
affected file by role (`cartridge`, `cartridge_clock`, `game_card`, `game_card_owner`, or
`card_1` through `card_4` by profile
card number). A `conflict` means the file changed externally. A
`storage_full` or `write_failed` result means replacement failed, while
`replacement_unconfirmed` means the file was replaced but storage did not
confirm it. The report omits this object when no save failures are pending.

The diagnostic report’s `worker_pacing` section counts guest execution
requests, including requests that produce no field. `late_requests` counts
finishes past the cumulative guest-time deadline. `max_late_ns` includes
lag before a restart of the schedule (`rebases`), which occurs beyond four
current request periods. `work_ns` measures wall time in those steps,
including rendering, save synchronization, output handoff and any stalls.
`requested_wait_ns` and `elapsed_wait_ns` total the positive timeouts and
actual time spent waiting for a command or the next step. A command can
shorten the wait and host scheduling can extend it. Paused idle time and
opening a game are excluded. Totals last until the session ends. These
worker deadlines do not measure display presentation or input latency.

`session.worker_run` describes only the latest uninterrupted stretch of
positive guest progress. It includes requests without a completed field.
Pause keeps it available for inspection. Resume, restart, a successful
state load, a halt or a step without clock progress clears it. The report
omits it until the first qualifying request. A refused load leaves it intact.

- `requests` counts steps in this stretch. `work_over_period`,
  `work_over_two_periods` and `work_over_four_periods` count work strictly
  longer than one, two and four times **that request's** guest period.
  These counts overlap. A step over four periods contributes to all three.
- `late_requests` counts late finishes. `late_bursts` counts groups of
  consecutive late finishes, `longest_late_burst` their maximum length and
  `consecutive_late` the length still open at the last request. An on-time
  finish ends a burst. A deadline rebase alone does not. Several fast steps
  can finish late after one long step.
- `max_work_ns` and `max_late_ns` are the peaks within this stretch.
  `max_work_request` and `max_late_request` identify the first occurrence
  of each with one-based **session** request numbers. Both lateness fields
  are zero when every step finished on time.

`worker_pacing.guest_ticks` is the guest clock at the report, at 93,750,000
ticks per guest second. It does not advance while paused and can move back
on restart or state load. For a paced play interval, take the difference
between reports bracketing the same uninterrupted timeline and divide by
93,750,000 and by independently measured active wall seconds.
Bound the marker timing error and keep stalls inside the active window. Do not use
request count, presented frames or the last worker window as a guest clock.

For a paired run, set `PINCH64_INPUT_DIGEST=1` before opening the game.
The diagnostic report then includes `session.input_sha256` for the
effective four-port inputs sampled by the worker after mapping. It covers
the same requests as `worker_pacing.requests`, including across resets and
state loads. Paused idle time and UI events add no samples. Open a new
session to start over. See [headless comparisons](../../docs/TESTING.md)
for the matching `--input-digest` format. This fingerprint can identify
known input sequences. Leave it off for ordinary reports.

During a game, `session.input_sampling` measures the handoff from the Qt
thread to the worker. It tracks the mapped keyboard state and the set of
mapped gamepad states (`keyboard` and `gamepads`) separately, before
combining them and applying stick settings or guest port preferences.
A pad connecting or disappearing can change that set. Repeating an unchanged
state adds no sample.

For each source, `samples` counts requests that picked up a change.
`superseded` counts earlier changes replaced before those pickups. For
example, pressing and releasing a key between requests can contribute one
sample and one superseded change even if the guest sees a neutral controller.
`last_request` uses the one-based `worker_pacing` count, or zero before
the first sample. `last_wait_ns`, `max_wait_ns` and `total_wait_ns` measure
time from publication of the latest change to pickup, using a monotonic
clock. Leaving gameplay discards pending changes. Totals last until the
session ends. The report contains no input values, device identifiers or
event timestamps from this measurement. It excludes physical input delay,
time before publication, guest polling and display latency.

The optional `worker_window` reports the last complete interval in the
current run. It counts whole requests until `guest_ns` reaches one second
of guest time, even if no image arrives. Its `work_ns` uses the same step
cost as the totals above, excluding pacing waits. Three consecutive
intervals above 110% of their own guest duration set
`sustained_over_budget`. Five consecutive intervals at or below 100%
clear it. These conservative observation thresholds distinguish persistent
pressure from a single slow request. A false flag does not establish
healthy audio or full speed. The costs can include compilation, I/O and
host preemption, so this signal cannot identify a CPU or GPU bottleneck.

Pause retains the observation for inspection. Resume, restart, successful
state load, a halt or a step without guest progress clear it. The report
omits the window until another full interval completes. This observation
does not change any quality setting or the guest clock.

During a game, `picture_quality` reports the effective picture setting
for [#14](https://github.com/boburning/pinch64/issues/14). Native
rendering is the only qualified scale and nothing changes during play
([GRAPHICS_STRATEGY](../../docs/GRAPHICS_STRATEGY.md)), so `mode` is
`fixed`, `scale` is `1` and `reason` is `only_qualified_setting`. There is
no Auto mode in the first beta
([D32](../../docs/DECISIONS.md#d32-delivery-boundaries)). `limit` is `no_picture_setting_helps` exactly while
`sustained_over_budget` is set, otherwise `null`. It inherits that flag's
scope and hysteresis: it names no CPU, RSP or GPU cause, it can stay set for
up to five windows after recovery, and it stays `null` for at least three
windows after each resume. The pause dialog shows the setting. While the
flag is set, the windowed footer says the game is running below full speed
and the pause dialog says it was before pausing.

`first_picture` reports whether the current run has started a VI field, for
#14's bounded startup. A run begins at open, Restart game or a temporary
state load. `starting` covers a slow first step such as cold compilation,
which advances no guest time. Any field ends the wait, including a dark one,
because the game owns its picture. After 10 seconds of guest time without
a field the value is `missing` and the play view replaces "Starting game…"
with a note that the file may not be a working game or may need other
hardware settings, and that the player can keep waiting or end the session.
Retail games measured for #14 started their first field within about one
second of guest time. The session keeps running, and nothing retries or
changes a setting. Guest time cannot reach the bound early on a slow host.
If the game stops before its first field, the value stays as it was and the
stopped-game problem explains the session instead.

During a game, the diagnostic report includes the session’s `audio_producer`
totals. `batches` counts processed guest audio batches. `unavailable_batches`
counts those skipped because the output was unavailable or reset during
conversion. `peak_queued_frames` measures the largest queue after a delivery,
including startup silence. `dropped_frames` counts output discarded at the
12,000-frame limit, oldest first, including any excess at the start of a
single oversized delivery. Both use 48 kHz stereo frames.

A `dry_restarts` event means the producer saw fewer than 16 frames before a
continuing batch. If the callback received everything it requested, the
next batch follows without added silence, even when the queue reached
zero. After a short pull the next delivery restores the 50 ms reserve
with silence. The first batch after a pause, guest audio gap, state load
or device reset starts a new interval. Session totals survive these breaks
and clear on End session. These observations cover the player queue before
SDL conversion. They cannot establish audible gaps or device latency.

The producer counts the silence it adds to the queue in 48 kHz stereo
frames. `startup_silence_frames` covers the first delivery of each interval.
If playable frames remain after a guest audio gap, only the top-up counts.
`recovery_silence_frames` covers the reserve restored after a short pull.
Several short pulls before one delivery trigger one refill. An interval
break cancels a pending refill. Neither counter includes quiet guest PCM
or the callback deficit in `missing_frames`. Queued silence can be cleared
before playback.

In `audio_callback`, `queued_frames` is the number of 48 kHz stereo frames
still in the player queue when the report is requested. Queue depth and
SDL pull totals come from one observation, even when the worker has not
published another field. The producer totals and `low_at_step_start`
reflect the latest worker publication. A running measurement can sample
`PlayerModel::diagnosticReport` during a stall and again after recovery.
The pause menu requests its report after clearing the queue, so its
current depth is zero. Use the session totals there to assess prior demand.

The `audio_callback` demand counters cover positive SDL pull requests
during active playback. After a pull, the queue has low reserve if it
cannot satisfy another request of the same size. The worker reads this
advisory flag without locking at the start of a step. A refill updates it
using the last request size. It does not change pacing or guest work.

- `requests` counts measured pulls. `low_after_pull` includes full pulls
  that leave too little reserve and all short pulls.
- `short_pulls` counts requests larger than the available queue.
  `missing_frames` totals their deficits in 48 kHz stereo frames.
- `low_at_step_start` counts worker steps that sampled low reserve.
  Several steps can observe one low period, or a refill can end it before
  the next step.

Measurement starts with the first queued batch, including startup silence.
Pause, a gap in guest batches, a state load or a device reset disarms the
signal until new output. The counters survive those breaks and reset for
a new game.

`audio_callback.trimmed_frames` counts the additional frames skipped when
pulls resume after an overflow. For example, if 2,400 frames overflow
without a positive pull, a subsequent 512-frame request trims 6,688 frames
from a full queue, supplies all 512 and leaves 4,800. A zero-length
request leaves the trim pending. Clearing the queue cancels it. The
session total includes trims while draining a guest's final audio.

In the same object, `failed_writes` counts SDL stream submissions that
returned an error. `failed_write_frames` totals the 48 kHz stereo frames
offered in those calls, including any startup silence. These session totals
include pulls draining the queue after guest audio stops. They survive device
recovery. A frame offered to SDL is separate from a queue deficit or a drop
at the queue limit. None of these counters measures audible endpoint loss.
