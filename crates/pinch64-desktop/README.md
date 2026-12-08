# pinch64-desktop

Thin SDL3 desktop adapter for the M1 direct-load diagnostic
([M1-03](https://github.com/boburning/pinch64/issues/23)). It runs one program,
such as [`cases/m1-input-video-audio`](../../cases/m1-input-video-audio/README.md),
in a window.

The guest machine, guest time and snapshot contents belong to `pinch64-core`.
The session around them (load, reset, one field per request, snapshot and
restore) belongs to `pinch64-host`, which the libretro adapter shares. This
crate owns only the desktop host side:

| Concern | Behaviour |
| --- | --- |
| Loading | The file is the raw program for the M1 direct test loader: copied to RDRAM `0x1000`, entered at `0xFFFFFFFF_A0001000`. This is a diagnostic, not cartridge boot. |
| Stepping | Each loop iteration samples input, holds it on controller port 1 and runs the guest to its next field boundary. A guest that stops for any other reason is reported once until a reset or state load resumes it, and the window keeps showing its last image. |
| Pacing | The host clock: one field per nominal field period (the core's `Machine::m1_nominal_field_rate`). If the host falls more than four fields behind, the schedule restarts instead of running a burst. `--no-pacing` runs as fast as the host allows. Guest time never depends on host time. |
| Video | The latest scanout, expanded from RGBA5551 to XRGB8888 by bit replication, in a streaming texture with nearest sampling. Logical presentation is 320×240 letterboxed; `--scale` sets the initial window size. |
| Audio | An SDL audio stream opened when the guest first produces PCM, at the guest rate rounded to whole hertz, signed 16-bit stereo, first halfword first. SDL resamples to the device. A reset or restore clears queued output. An incomplete guest capture is reported once and the captured samples are still played. Without an audio output (no device, or SDL's audio cannot start), this is reported once and the diagnostic runs silently; `--audio-dump` still works. |
| Input | Keyboard (below), or a per-field script with `--input`. |
| State | F5 saves `pinch64-host`'s state envelope (the loaded program's SHA-256 and the core snapshot), F7 restores it. It goes to the `--state` file, written through a temporary `.partial` file and a rename so that a failed write keeps the previous state, or to one in-memory slot without it. State saved from another program, or damaged, is rejected and leaves the running session unchanged. The libretro adapter's serialized state is the same envelope, zero-padded. |

Not provided: gamepads, configurable keys, save RAM, cartridge loading, UI, and
audio/video synchronisation beyond host-clock pacing.

## Keys

| Key | Controller | Key | Controller |
| --- | --- | --- | --- |
| Arrows | Stick (±127, up is +Y) | T / G / F / H | D-pad up / down / left / right |
| X | A | A | L |
| C | B | S | R |
| Z | Z | I / K / J / L | C up / down / left / right |
| Enter | Start | | |

F1 resets (reloads the program into a fresh machine), F5/F7 save/load state,
and Esc quits.

## Automation

`--frames N` exits after N fields, after letting queued audio play out (at most
two seconds). With it, `--screenshot FILE.bmp` saves the presented window as BMP
just before the last present. Use `--scale 1` for one window pixel per guest pixel.

`--input SCRIPT` replaces the keyboard with a script, and `--record SCRIPT`
writes the controller input actually used. It does not record F1/F5/F7. A script line `FIELD 0xBUTTONS X Y` holds that
state from field `FIELD` on. Fields are counted from 0, and `#` starts a comment.

`--audio-dump FILE` writes exactly the PCM handed to SDL, as interleaved signed
16-bit little-endian stereo. SDL's own output is resampled: SDL 3 opens
playback devices at 44,100 Hz or more, so device output is not sample-exact.

Headless runs use SDL's own drivers, for example:

```bash
SDL_VIDEO_DRIVER=offscreen SDL_AUDIO_DRIVER=disk SDL_AUDIO_DISK_OUTPUT_FILE="${TMPDIR:-/tmp}/disk.raw" cargo run --locked -p pinch64-desktop -- --scale 1 --frames 6 --no-pacing --input fixture.script --audio-dump "${TMPDIR:-/tmp}/pcm.raw" --screenshot "${TMPDIR:-/tmp}/shot.bmp" cases/m1-input-video-audio/program.bin
```

where `fixture.script` holds the fixture's two controller states:

```text
0 0x8800 32 -16
1 0x4021 0 127
```

## Building

`sdl3` builds SDL 3.4.22 from source and links it statically, without the
subsystems this adapter does not use (gamepads and HIDAPI among them). It needs
CMake, a C compiler and the development packages in SDL's
`docs/README-linux.md`; the Ubuntu 24.04 list `Required` installs is in
[`ci.yml`](../../.github/workflows/ci.yml). See
[dependencies](../../docs/DEPENDENCIES.md#cargo-graph) for the native inputs
and licenses.
