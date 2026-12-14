# Native Windows follow-up, December 14, 2026

Original measurement inputs at `32ef95eb44335745fbf3cebb93f5bb4b3d921ca0`,
combining draft `401eccd4` with the same worker and Qt player at
`593eb2cd6068071122df62cd188692cb60a92277` (#1090). No changes to the
shared code. Later occupied Pak recovery (#1092) is outside these numbers.
Use the [repaired revision](#review-repair-and-scope) for reproduction.
The [earlier software record](EVIDENCE.md) has different inputs.

## Reproduction

The executable has since been retired. Use the [repaired source checkout](https://github.com/boburning/pinch64/tree/32de1a0b7c6630043344ad31941f4d59dc5d7933)
for this protocol; the [archive index](README.md) distinguishes the earlier
software runs and later merged-source verification.

Use an interactive x64 VS 2022 Developer shell, Rust 1.100.1, Qt 6.12.1
MSVC x64, CMake 3.31.12, Ninja for Qt and default VS generator inside
Cargo. Export the tree and pinned submodule to a short local path or use
a fresh checkout. Use [Qt build and install](https://github.com/boburning/pinch64/blob/32de1a0b7c6630043344ad31941f4d59dc5d7933/frontend/qt/README.md) with
`-G Ninja -DPINCH64_QT_TESTS=ON`, Release and native CPU OFF. Run
`pinch64-workflow.exe` with both fixture variables from CTest. Use the
[probe build](https://github.com/boburning/pinch64/blob/32de1a0b7c6630043344ad31941f4d59dc5d7933/frontend/slint-qualification/README.md#native-rendering-trial) and copy its release exe
to a separate empty stage. Launch from a third directory with only System32
and Windows on PATH, clearing inherited Qt, QML, SDL and player overrides.
Use QSG_INFO=1 and QT_FORCE_STDERR_LOGGING=1 for observation. Leave
QT_D3D_NO_VBLANK_THREAD unset so configurePlayerWindowUpdates sets 1.
Require the reported WGPU30 adapter on stderr. A missing callback, software
fallback or the guest Vulkan log alone cannot establish accelerated UI.

Give both fresh profiles setup.bin containing ASCII P64SET then bytes
`04 00 00 00 00 00 04 04 04 04 00` (4 MiB, automatic ports and Paks,
solo pause off). Let Slint create its own marked profile first or create a
new disposable directory with an empty qualification.profile. Never add
that marker to an existing user directory. Use Qt's positional game and
Slint's Open game. Pass --profile with absolute paths throughout.

The standard fill-input.z64 SHA-256 is
`aa26f6611d18247b64a697ecba7d165e067f184e6e06e7f8b686c4b9c754a89d`.
For a visible cadence signal, in a disposable copy of make-fixture.rs in
the same directory insert `code.push(0x2413_0000);` before
`let read = code.len();`, replace the A mask instruction (0x31ad_0080)
with `code.extend([0x2673_0001, 0x326d_0004]);`, and change both green
halfwords 07c1 to f981. Build exactly as for the regular fixture. This
toggles a small green component on red every four VI polls, retaining PCM
and progress. Verify SHA-256
`415341e3ade2599c274bb79ec61f49a4a2578354c484c15ed40ebd076b026d72`.
Neither fill represents complex game rendering. Limit costs to this UI
and worker smoke comparison.

## Frozen comparison after Qt calibration

Three Qt pulse runs gave 150 color observations including initial per 10 s,
66.65–66.69 ms median interval, 72.49–72.76 p95, 73.44 worst. Median
desktop sampling period 6.01–6.05 ms, worst 12.22. CPU 0.134–0.144 core,
337.1–337.7 MiB final working set, Windows GPU Engine 3D 1.027–1.037%.
Use three serial pairs, reversing order in the middle. Same 1060×690
client, primary 2560×1440 display, red-family readiness then 700 ms
settling. Poll GetPixel on the desktop DC at client center with 3 ms sleep,
no forced app grabs. Separate stock runs post X down/up six times with
150 ms dwell after each desktop response. Record warm launch to first
visible titled HWND (10 ms polling), transitions, input-to-desktop,
process CPU and working set, PID GPU Engine utilization and host load.
Use floor(q × (n−1)) on sorted samples. Treat outside-range costs as
findings. Look for missing color cycles, repeated extra guest fields of
input delay or loss of audio/progress, and require repeatable practical
savings beyond both scatter and sampling granularity plus net maintenance
benefit and reviewed policy resolution to switch. No release threshold.

## Results

Windows 11 Home build 26300, AMD RX 9070 XT, Windows driver
32.0.32029.2010, three 2560×1440 displays, reported 165 Hz. All timed
gameplay used the primary desktop, reference player configuration
(`player`, native CPU OFF), ordinary guest pacing and the same PCM.
Qt Quick created a D3D11 QRhi on the Radeon. The only native Slint backend
in this graph was Winit. The FemtoVG rendering notifier reported WGPU30
Vulkan on the discrete Radeon, vendor 4098, device 30032, AMD proprietary
26.11.2 (LLPC). Both guest logs selected the Radeon via paraLLEl-RDP
Vulkan. Both logged the existing AMD arithmetic workaround.

[Run summaries](evidence/windows.json) use q/s for Qt/Slint, A–C for
calibration, 1–3 in QS/SQ/QS order, 4 for a replacement input pair.
Arrays are p50, p95, p99, maximum in ms. Sample is polling gap, n includes
the first color, colors are GDI COLORREF, duration is seconds. Process
times divided by elapsed seconds give core equivalents. RSS and peak are
working set MiB at end and process peak. GPU entries are percent by PID
and engine over each interval. host_pct uses GetSystemTimes over launch
through exit. No concurrent builds by this session. Background activity
varied considerably (7–53%). OS caches were warm, profiles fresh.

| Endpoint | Qt | Slint |
| --- | ---: | ---: |
| Pulse changes in 10 s | 149, 150, 149 | 150, 149, 149 |
| Median change interval, ms | 66.67–66.68 | 66.66–66.69 |
| p95 change interval, ms | 72.52–72.75 | 67.21–72.05 |
| Worst interval, ms | 78.73 | 73.42 |
| Pulse CPU cores | 0.111–0.142 | 0.108–0.164 |
| Pulse final working set, MiB | 335–337 | 267–270 |
| Pulse GPU 3D, % | 1.004–1.020 | 1.084–1.120 (two valid) |
| Warm pulse launch to HWND, ms | 516–580 | 323–466 |
| Input medians, ms (complete pairs 2–4) | 19.01–19.34 | 16.66–17.79 |

Both desktop samples tracked the expected four-field changes without
sustained freezes. The edge count varies with start phase. Neither center
samples nor worker fields resolve individual swaps, drops, queue depth,
physical scanout or speaker latency. Sub-sample response differences are
inconclusive. Slint exceeded Qt calibration CPU twice and fell below it
once. Host load was highest on the slowest Slint run. The consistently
higher 3D counter is under 0.1 percentage point above calibration, with
similar compute activity. The first Slint GPU query failed (null). Enlarged
the PDH array buffer for following samples. Whole-process counters include
both guest and UI, so cannot isolate uploads or assign a framework cause.

Slint input 1 and its immediate retry lost foreground to another app and
timed out on the second press with the center red. Kept Qt input 1 and
repeated the pair after 3. All completed stock input runs also verified
the whole expected save after C and window close. Qt input 4's last release
took 333.79 ms against 23.98 worst in calibration. This would be perceptible.
The process showed no corresponding logged pipeline stall. Do not discard
the outlier or assume a toolkit cause.

Startup favors the smaller Slint Home window here. Qt auto-opens the game,
Slint waits for Open game. The HWND marker excludes actual game readiness. Qt initially appeared on the
right display and Slint on the primary. Both were then moved to the same
primary client origin (208,151). The startup samples include that placement
difference.
The first diagnostic windows took 759 and 1725 ms respectively and both
logged guest shader compilation during play. No cold cache claim. The Qt
stage was about 138 MB including runtime and plugins. The Slint executable
was about 30 MB, depending on system components. These are local launch
artifacts on a development PC, without full notices or clean-machine proof.

## Native controls

Qt workflow 24 passed, zero failed or skipped, including blocked progress
and copy recovery. Ran the executable directly because ctest was absent.
Window updates used the default timer. Separate staged runs observed
green on a posted X press, then red after native minimize/restore before
key-up. Both opened active Windows audio sessions on Speakers (DX5 II).
All four XInput slots reported disconnected. A wireless adapter and virtual
bus do not establish a controller. Physical navigation, hotplug, endpoint
switching, listening quality and reconnect remain unverified.

At per-process scale 1.5 (QT_SCALE_FACTOR and SLINT_SCALE_FACTOR), UI
Automation reported enabled invokable Resume game and End session buttons.
Qt initially focused Resume and Tab moved to Fullscreen. Slint exposed no
focused pause button initially and Tab reached Fullscreen. UIA Invoke
resumed red output. Slint Home exposed the named Cartridge path edit.
Qt Resume height changed from 42 to 63 device pixels and Slint from 32 to
48. These are toolkit scale and UIA checks, not Windows text-only settings
or screen-reader speech. Fullscreen reached 2560×1440 via Qt F11 and
Slint UIA. Sampled pure-red interiors at 1.5× were 1182×894 and 940×710
respectively, consistent with the 4:3 aperture allowing for non-red edges.
Minimize and restore included a Slint observation with foreground still
elsewhere. These tests use injected messages and native window transitions,
not physical key timing.

## Edit and stage

In disposable branches from 32ef95eb, change Resume game to Continue game.
Qt changed Main.qml's ordinary label only (0f0618f0). Slint changed button
text, accessible label and both semantic lookups (87e3ef34). No callback
or warning-path changes. Inspected the diffs, rebuilt each release and
restaged, using the stock UIA interaction with the new name. Warm wall
seconds including VS shell and deployment, one sample per case:

| Command | No change | Edit |
| --- | ---: | ---: |
| Ninja player target, parallel 6, CMake install | 6.77 | 14.21 |
| Cargo native-gpu and exe copy | 2.54 | 10.94 |

A first Qt restage against a running test failed on a locked Qt6Core.dll.
Used a separate empty stage for each no-change run and the same idle stage
for its edit. Slint's new control also needs its string-based tests updated.
This small edit saves a few seconds overall, with similar incremental
penalties. It does not measure a representative screen rewrite. Initial
builds overlapped. Qt used a cached SDK. The old locked Slint feature
compiled in 4m28 including downloads but its old ABI was never executed.
The updated build hit RC1107 with Ninja for SDL. Returning to the default
VS generator succeeded in 1m43 with partially warm artifacts. Acquisition
and comparable clean compile times were not isolated. Both still require
native tooling.

## Progress and audio checks

The staged executable SHA-256 values were
`8f10f3797032eeebec1d166401a826cad2d5d9aa4a88c20abc1d353d1131765c`
(Qt) and `0e93532c7141cd62f913850366995024d8694b2eeb4462c7e6519248ca8767ac`
(Slint). On both, verified all 32768 bytes after boot, posted C for B,
paused and used UIA End session. Cold reopen in another process with the
same profile repeated this. Expected big-endian words 0, 1, 2, 3 with
every remaining byte FF follow from erased SRAM and the guest ADDIU.

The probe's native --report runs separately exercised [fresh](evidence/windows-first.json),
[reopen](evidence/windows-second.json), [conflict](evidence/windows-conflict.json)
and [immediate close](evidence/windows-close.json). Follow README commands
without --headless, --captures or dummy device overrides. Keep the native
window active. Initial reopen lost foreground after the red frame and did
not reach green. Stopping via WM_CLOSE after about 40 seconds correctly
failed the incomplete journey (misleading null error and Ok diagnostic).
Reran from a fresh profile, foregrounding the owned window on creation.
All four passed. The external 66 survived and the copied 1 matched the
[original independent oracle](evidence/save-oracle.json) with completion
receipt. The close immediately after Open is a dispatched logical event
before a current poll. It does not time an OS close during disk I/O.

A separate measurement-only build printed PinchView audioHealth and workNs
every 101 fields in each poll callback. At field 606 the Qt and Slint
workers showed 809 and 810 ms accumulated work respectively, with 980
and 976 audio pull requests. Both recorded zero short pulls, failed writes,
dropped frames or dry restarts. However 19 and 21 batches respectively
were unavailable by field 101. Neither count increased through field 606.
The shared mixer skips batches while the endpoint is unavailable or
resetting. This is a real startup gap to investigate under #11, without
enough evidence to blame either UI. No permanent instrumentation or device
changes were needed.

## Follow-up on anomalies

* Repeated with 48 X transitions each, checking foreground before posting.
  Qt median/p95/worst 17.86/25.91/38.35 ms and Slint 18.43/25.80/36.04.
  The 334 ms release did not recur. Its cause remains unknown. If observed
  again, trace message dispatch, field completion and compositor presents
  together before changing presentation policy.
* Sampled the Fullscreen button's top edge on the desktop before and after
  Tab. Qt gained an amber ring and Slint a white border. In a separate
  fresh Slint profile, replaced the paused boot word 0 with 66 and invoked
  End via UIA. A posted WM_CLOSE left the window visible. UIA exposed and
  invoked the enabled Copy saves and end button. Verified the full live 0
  copy and external 66 independently. This supplements the dispatched tests.
* Qt copy recovery emitted a deprecated implicit signal parameter warning.
  Explicitly read the feedback properties in both similar announcement
  handlers (233acedd). Rebuilt and restaged the production player and
  repeated the Windows workflow, 24 passed with no warning or skip. The
  change is outside the paired timings and does not establish speech output.

## Review repair and scope

The first timing series and interaction logs predate the callback repair.
Review found that the worker received a pointer derived from a Box before
that Box moved. The prior runs cannot establish safe ownership. At
`32de1a0b7c6630043344ad31941f4d59dc5d7933` the probe borrows a stable
Arc allocation through worker join. An interrupted report now names the
unfinished stage. Use this revision for reproduction. Its staged executable
SHA-256 was `7bbbd391a6ebabc414c5421691b1117f82175b80c29b1b6735204d88f5ae6057`.
Locked release native-gpu build and probe Clippy passed (a shared Windows
dependency still warns about unused mut). Repeated all four native report
runs with the repaired executable and verified complete fixture saves.
See the [PR](https://github.com/boburning/pinch64/pull/1000) for the
post-repair paired check and independent review.
