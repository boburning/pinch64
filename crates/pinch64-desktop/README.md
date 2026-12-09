# pinch64-desktop

Thin SDL3 desktop adapter for the M1 direct-load diagnostic
([M1-03](https://github.com/boburning/pinch64/issues/23)). It runs one program,
such as [`cases/m1-input-video-audio`](../../cases/m1-input-video-audio/README.md),
in a window. With `--cartridge` it boots a cartridge image instead. See
[Cartridges](#cartridges) for the current diagnostic invocation and the
[product roadmap](../../docs/PRODUCT_ROADMAP.md#delivery-sequence) for the
planned standalone launcher and accessibility scope.

The guest machine, guest time and snapshot contents belong to `pinch64-core`.
The session around them (load, reset, one field per request, snapshot and
restore) belongs to `pinch64-host`, which the libretro adapter shares. This
crate owns only the desktop host side:

| Concern | Behaviour |
| --- | --- |
| Loading | The file is the raw program for the M1 direct test loader: copied to RDRAM `0x1000`, entered at `0xFFFFFFFF_A0001000`. This is a diagnostic, not cartridge boot. |
| Stepping | Each loop iteration samples input, holds it on the controller ports (see Input) and runs the guest to its next field boundary. A guest that stops for any other reason is reported once until a reset or state load resumes it, and the window keeps showing its last image. |
| Pacing | The host clock: one field per nominal field period (the core's `Machine::m1_nominal_field_rate`). If the host falls more than four fields behind, the schedule restarts instead of running a burst. `--no-pacing` runs as fast as the host allows. Guest time never depends on host time. |
| Video | The latest scanout, expanded from RGBA5551 to XRGB8888 by bit replication, in a streaming texture with nearest sampling. Logical presentation is 320×240 letterboxed; `--scale` sets the initial window size. |
| Audio | One SDL audio stream opened when the guest first produces PCM, at 48 kHz signed 16-bit stereo, first halfword first. `pinch64-host`'s resampler converts each guest rate to it (cubic interpolation) and keeps its phase across guest rate changes, so a rate change continues the same stream without a gap. The conversion ratio is steered by at most 0.5% from the measured queue to hold about 50 ms of output, absorbing drift between guest-time pacing and the device clock; output starts, and restarts after a guest gap or after the queue runs dry, with silence up to that target. The queue is bounded at 250 ms, past which new output is dropped (as under `--no-pacing`). On exit, underruns and dropped frames are reported if any occurred. An underrun is a field at which the queue had run dry (under 16 frames, since SDL keeps a few resampler padding frames when the device is not at 48 kHz) although the guest produced PCM in the previous field; a guest gap is not counted. A reset or restore clears queued output and the resampler. An incomplete guest capture is reported once and the captured samples are still played. Without an audio output (no device, SDL's audio cannot start, or a write to the stream fails), this is reported once and the diagnostic continues without sound; `--audio-dump` still works, and its write errors stay fatal. |
| Input | Keyboard (below) and SDL gamepads, or a per-field script with `--input`. Each gamepad takes the lowest free controller port when SDL reports it and keeps it until it is disconnected; the program's output names the port. The keyboard also plays controller 1, its buttons combined with controller 1's pad and its arrows winning over that pad's stick. A direct-load program reads controller 1 only. In cartridge mode, an input script plays all four controllers, and a recording records all four. A pad connected while all four ports are taken is not used until it is reconnected. Pads have no deadzone, as in the libretro core, where the frontend owns it. A pad plugged into ports 2–4 can stop the guest in the narrow case `Machine::set_extra_controller` describes, as in the libretro core. |
| State | F5 saves `pinch64-host`'s state envelope (the loaded program's SHA-256 and the core snapshot), F7 restores it. It goes to the `--state` file, written through a temporary `.partial` file and a rename so that a failed write keeps the previous state, or to one in-memory slot without it. The temporary file is flushed to disk before the rename (and, on Unix, the rename after it; if only that last step fails, the save is reported as done but not synced), the new file takes the mode (on Windows, the read-only flag) of the one it replaces, set before any data is written (owner and ACLs are not copied, and a filesystem that refuses the mode fails the write and keeps the previous file), and a symlinked `--state` keeps its link: the file it names is replaced, and the temporary `.partial` file is written next to that file, in its directory. A dangling link is replaced by the new file. State saved from another program, or damaged, is rejected and leaves the running session unchanged. The libretro adapter's serialized state is the same envelope, zero-padded. |

Not provided: configurable keys or buttons, UI, and audio/video synchronisation
beyond host-clock pacing and audio queue steering.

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

## Gamepads

SDL's standard gamepad layout, as the libretro core maps a RetroPad:

| Gamepad | Controller | Gamepad | Controller |
| --- | --- | --- | --- |
| South (A on Xbox, Cross) | A | Left stick | Stick (the high byte of SDL's value, with Y negated first so that up is +Y) |
| West (X on Xbox, Square) | B | Right stick past half | C up / down / left / right |
| Left trigger past half | Z | Left / right shoulder | L / R |
| Start | Start | D-pad | D-pad |

## Automation

`--frames N` (N ≥ 1) exits after N fields, after letting queued audio play out (at most
two seconds). `--screenshot FILE.bmp` saves the presented window as BMP just
before the last present, after `--frames` fields or at the end of a replayed
recording; a run that ends otherwise, or runs no field, says it took none. Use
`--scale 1` for one window pixel per guest pixel.

`--input SCRIPT` replaces the keyboard and gamepads with a script, and `--record SCRIPT`
writes the controller input actually used. It does not record F1/F5/F7. A
script line `FIELD 0xBUTTONS X Y` holds that state from field `FIELD` on.
Fields are counted from 0, and `#` starts a comment. Those lines are
controller 1. `FIELD port P 0xBUTTONS X Y` connects controller `P` (2 to 4)
with that state from field `FIELD` on, and `FIELD port P none` empties it;
controllers 2–4 start empty, so a script without such lines leaves them empty.
Each controller's fields increase strictly, and change lines come in field
order. The direct-load diagnostic reads and records controller 1 only, and
ignores port lines with a note.
A recording starts with two identity lines: `program SHA256` (the loaded
program) and `start fresh` or `start state SHA256 FIELD` (the state file
restored before field `FIELD`; the SHA-256 is of the state envelope, so a
libretro state and the same desktop state file match); cartridges use
`start boot` lines, [below](#cartridges). A replay refuses a script
whose identity lines name another program or start; hand-written scripts may
omit them. A recording ends with `end FIELD`, the first field it does not
cover, and a replay stops there rather than holding the last input into fields
that were never recorded; `--screenshot` is then of the last field run. A script
that ends before the run's first field is refused. A reset or state load from
the keyboard ends the recording, the trace and a pending `--save-state-at`,
because the sequence no longer describes one timeline.

`--audio-dump FILE` writes exactly the guest PCM, before host resampling, as
interleaved signed 16-bit little-endian stereo at the guest's rate. Device
output is resampled to 48 kHz and steered, so it is not sample-exact.

Headless runs use SDL's own drivers, for example:

```bash
SDL_VIDEO_DRIVER=offscreen SDL_AUDIO_DRIVER=disk SDL_AUDIO_DISK_OUTPUT_FILE="${TMPDIR:-/tmp}/disk.raw" cargo run --locked -p pinch64-desktop -- --scale 1 --frames 6 --no-pacing --input fixture.script --audio-dump "${TMPDIR:-/tmp}/pcm.raw" --screenshot "${TMPDIR:-/tmp}/shot.bmp" cases/m1-input-video-audio/program.bin
```

where `fixture.script` holds the fixture's two controller states:

```text
0 0x8800 32 -16
1 0x4021 0 127
```

## Cartridges

`--cartridge IMAGE` boots a cartridge image (any of the three dump byte orders)
through `pinch64-host`'s cartridge session: the core authenticates the image
and runs the guest's own IPL3, and each loop iteration runs to the next VI
field start ([#31](https://github.com/boburning/pinch64/issues/31)).

| Concern | Behaviour |
| --- | --- |
| Save | `--save FILE` is the cartridge's save file, and this adapter is its only writer. An existing file is the committed save at boot; its size must match the image's save board, or boot is refused and the file kept. The file is replaced, through the same `.partial` write and rename as state files, at the end of every field whose committed EEPROM, SRAM or FlashRAM bytes differ from the file, and at exit. A save the guest never changes is not written. A killed process leaves the previous or the new whole save (checked on Linux only); power loss and OS crashes, which also depend on the storage stack, are not qualified. Without `--save`, a changed save is reported once and lost at exit. For an image with no recognized save board, an existing file refuses boot and a missing one is reported as unused. |
| Video | Built with `--features rdp`, a paraLLEl-RDP renderer draws guest RDP work and scans out each field start, presented like the diagnostic's image. Without the feature, or when no Vulkan device is usable (reported at start), a guest that draws stops with the core's unsupported-access report. |
| Pacing | Guest time: each request is paced to the nominal 93.75 MHz ticks it retired, so the field rate follows the guest's own VI timing (PAL or NTSC). A blank VI ends each request after `pinch64-host`'s field budget. A halted session retires nothing and waits one nominal 60 Hz period per request. `--frames` counts requests, including blank and halted ones. |
| Controller Pak | `--controller-pak FILE` inserts a Controller Pak in controller 1, with the file as its 32 KiB memory, owned and written like the save file. An existing file must hold exactly 32,768 bytes, or boot is refused and the file kept. A missing file is a new Pak whose memory is all zeros. It holds no file system, so most games that use it report it as unformatted or damaged and offer to initialize it; this adapter does not invent one. `--save` and `--controller-pak` must name different files. Without the option, controller 1 has no Pak. |
| Rumble Pak | `--rumble-pak` inserts a Rumble Pak in controller 1 instead; it holds no data and conflicts with `--controller-pak`. While the guest runs its motor, controller 1's gamepad vibrates at full strength on both of SDL's motors. The request expires after 250 ms and is renewed each field; because it expires, SDL stops the pad when it is closed, on an error exit too. SDL enforces the expiry only when the adapter pumps events, so a stall inside a field does not stop the pad. The pad stops when the guest halts, when F1 or F7 changes the timeline (the next field's motor state decides), and at exit. A pad that cannot vibrate is reported once. The first field whose motor runs without a gamepad in controller 1 is reported. The motor follows the guest when an input script plays controller 1, too. |
| Keys | As above. F1 cold-boots the same image with the current committed save and the same Pak, a Rumble Pak's motor stopped. F5/F7 save and load one in-memory state, which includes the save board and the Pak, so a load also restores both files at the end of the next field; they are unavailable while the renderer is attached. |

`--input`, `--record` and `--trace` work as in [Automation](#automation) and
[Replay and restore](#replay-and-restore-m1-05), with one field per request
(blank and halted requests included). A recording's `program` line is the
cartridge's canonical SHA-256, so it replays from any dump byte order. Its start
is `start boot`, followed by `save SHA256` for a save file read at boot and
`pak SHA256` for an inserted Controller Pak's starting memory (a new, all-zero Pak
included), or `rumble` for a Rumble Pak. A save file that holds a blank board still counts as a save file.
Cartridge and direct-load starts never match, so neither mode replays the
other's recordings, even for the same file. A run replaces the save and Pak
files as the guest writes them, so to replay a recording again, put the starting
files back first; a replay with other files, or another choice of Pak, is
refused. The trace's scanout is the renderer's image at each field start, so it
is `-` without `--features rdp` or a usable Vulkan device. Traces compare only
between runs with the same renderer and device: the renderer writes RDRAM, which
the state digest covers, and without one a guest that draws stops. F1 and F7 end
the recording and the trace, as for the diagnostic. `--state`, `--restore` and
`--save-state-at` do not apply to cartridges yet: cartridge states exist only in
memory.

`tests/cartridge.rs` runs the binary through SDL's offscreen video with
authored images booted by libdragon's compatibility IPL3: the save file across
three boots, a session killed eight times (SIGKILL, at spread delays after it is seen to commit a save, so some kills land during later writes) that always leaves a whole save the next boot continues from, a refused save size, an unchanged save that is never written, a
drawing guest that is rendered (`--features rdp`, checked on lavapipe) or stops
with a report, and recordings that replay to the same trace from either dump
byte order, from a blank board and from a save file, and are refused with
another save. A guest that counts in its Controller Pak checks the Pak file
across five boots, the `pak` and `save … pak …` identities, a Pak recording
refused without its Pak, a refused Pak size, a Pak file that is also the save
file, and `--controller-pak` without `--cartridge`. A guest that starts a Rumble
Pak's motor checks that the motor reaches the adapter (reported once without a
pad), the `rumble` identity and its refusal without a Rumble Pak or with a
Controller Pak, and `--rumble-pak` without `--cartridge` or with
`--controller-pak`. Unit tests drive the vibration requests and an SDL virtual
pad, which has no motors. To check a real input path and its rumble
without a physical pad, [`tools/virtual-gamepad`](../../tools/virtual-gamepad/README.md)
creates an OS-level pad through Linux uinput, plays every mapped input into
this binary and records SDL's force-feedback requests.

## Replay and restore (M1-05)

- `--trace FILE` writes one line per field in `pinch64-host`'s trace format:
  - the field number;
  - the core's canonical state digest;
  - the field's new scanout as XRGB8888 pixels (`WxH:` and their SHA-256), or
    `-` if the field produced none, whatever the window still shows;
  - the PCM delivered during that field (`FRAMES:` and its SHA-256).
- `--save-state-at FIELD` writes the `--state` file at the boundary before
  field `FIELD`. A run that ends without reaching that boundary fails, and a
  field before the first is refused. F5 writes the same file, so an F5 after
  the scheduled save replaces it.
- `--restore FILE --from-field FIELD` restores a state file before the first
  field and numbers fields from there.

State files are `pinch64-host`'s envelope. The libretro adapter serializes
the same envelope, zero-padded, so a state from either adapter restores in the
other.

`tests/replay.rs` runs this binary and the libretro core with one recorded
sequence. The libretro core is driven through its C entry points, with the
digest read from its serialized state. The traces must agree field by field:

- from a fresh load;
- after libretro reloads its own state in place;
- after either adapter restores either adapter's state into a fresh instance.

The presented images and PCM must be the fixture README's. For example:

```bash
cargo test --locked -p pinch64-desktop --test replay
```

```bash
SDL_VIDEO_DRIVER=offscreen SDL_AUDIO_DRIVER=dummy cargo run --locked -p pinch64-desktop -- --scale 1 --frames 8 --no-pacing --input fixture.script --record "${TMPDIR:-/tmp}/recorded.script" --trace "${TMPDIR:-/tmp}/whole.trace" --state "${TMPDIR:-/tmp}/split.state" --save-state-at 3 cases/m1-input-video-audio/program.bin
```

```bash
SDL_VIDEO_DRIVER=offscreen SDL_AUDIO_DRIVER=dummy cargo run --locked -p pinch64-desktop -- --scale 1 --frames 5 --no-pacing --input fixture.script --restore "${TMPDIR:-/tmp}/split.state" --from-field 3 --trace "${TMPDIR:-/tmp}/continued.trace" cases/m1-input-video-audio/program.bin
```

The second trace equals the last five lines of the first.

Coverage and limits:
- The sequence is defined per guest field, the unit each adapter runs. Input
  is held for the whole field.
- Field numbers after a restore come from `--from-field`, not from the state.
- RetroArch's own replay (BSV) and state files were not exercised with these
  traces.
- Input-only replay across different builds, complete-console snapshots and
  netplay are outside M1.

## Building

`sdl3` builds SDL 3.4.22 from source and links it statically, without the
subsystems this adapter does not use (GPU, camera, haptic, power, sensor,
dialog and tray). It needs
CMake, a C compiler and the development packages in SDL's
`docs/README-linux.md`; the Ubuntu 24.04 list `Required` installs is in
[`ci.yml`](../../.github/workflows/ci.yml). See
[dependencies](../../docs/DEPENDENCIES.md#cargo-graph) for the native inputs
and licenses.
