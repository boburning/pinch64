# Native Windows follow-up, December 14, 2026

Reproduce the pair at `32ef95eb44335745fbf3cebb93f5bb4b3d921ca0`,
combining draft `401eccd4` with the same worker and Qt player at
`593eb2cd6068071122df62cd188692cb60a92277` (#1090). No changes to the
shared code. Later occupied Pak recovery (#1092) is outside these numbers.
The [earlier software record](EVIDENCE.md) has different inputs.

## Reproduction

Use an interactive x64 VS 2022 Developer shell, Rust 1.100.1, Qt 6.12.1
MSVC x64, CMake 3.31.12, Ninja for Qt and default VS generator inside
Cargo. Export the tree and pinned submodule to a short local path or use
a fresh checkout. Use [Qt build and install](../qt/README.md) with
`-G Ninja -DPINCH64_QT_TESTS=ON`, Release and native CPU OFF. Run
`pinch64-workflow.exe` with both fixture variables from CTest. Use the
[probe build](README.md#native-rendering-trial) and copy its release exe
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
