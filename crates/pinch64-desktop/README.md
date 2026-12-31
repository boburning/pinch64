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
| Pacing | The host clock: one field per nominal field period (the core's `Machine::m1_nominal_field_rate`). A host that falls behind runs fields without waiting until it is back on schedule; past sixteen fields (at most 267 ms) the schedule restarts instead. This diagnostic does not trim its audio stream after a repaid lag, so output can stay up to that much later for a while. `--no-pacing` runs as fast as the host allows. Guest time never depends on host time. |
| Video | The latest scanout, expanded from RGBA5551 to XRGB8888 by bit replication, in a streaming texture with nearest sampling. Logical presentation is 320×240 letterboxed; `--scale` sets the initial window size. |
| Audio | One SDL audio stream opened when the guest first produces PCM, at 48 kHz signed 16-bit stereo, first halfword first. `pinch64-host`'s resampler converts each guest rate to it (cubic interpolation) and keeps its phase across guest rate changes, so a rate change continues the same stream without a gap. The conversion ratio is steered by at most 0.5% from the measured queue to hold about 50 ms of output, absorbing drift between guest-time pacing and the device clock; output starts, and restarts after a guest gap or after the queue runs dry, with silence up to that target. The queue is bounded at 250 ms, past which new output is dropped (as under `--no-pacing`). On exit, underruns and dropped frames are reported if any occurred. An underrun is a delivery (one per AI rate in a field) at which the queue had run dry (under 16 frames, since SDL keeps a few resampler padding frames when the device is not at 48 kHz) although the guest produced PCM in the previous field; a guest gap is not counted. A reset or restore clears queued output and the resampler; a field without guest PCM also resets the resampler, so audio from before a guest gap does not play after it. An incomplete guest capture is reported once and the captured samples are still played. Without an audio output (no device, SDL's audio cannot start, or a write to the stream fails), this is reported once and the diagnostic continues without sound; `--audio-dump` still works, and its write errors stay fatal. The stream is on SDL's default playback device. When the backend reports a new default, SDL moves the stream there; when the default device is removed, SDL holds the stream on a silent stand-in that consumes output in real time until a new default is reported, and the host counters cannot tell that apart from playback. If SDL cannot move the stream, it stays on the old device; if that device is later removed, SDL reports it and the stream is reopened at the next guest PCM, with a message, and a failed reopen is reported. For PulseAudio and PipeWire, losing the last listed playback device releases the stream and service connection. If PulseAudio still lists other devices but retains the removed device, the desktop allows one second for migration before checking again on guest PCM and reconnecting if necessary. If SDL audio initialization fails, guest PCM triggers another initialization attempt at most once per second of host time. Once SDL audio is initialized, an output that could not open is tried again at the next guest PCM after SDL reports a new playback device; the desktop reports the failure once. On Linux a failed stream open also allows fresh driver selection after one second, so a fallback driver without a usable output does not strand playback. |
| Input | Keyboard (below) and SDL gamepads, or a per-field script with `--input`. Each gamepad takes the lowest free controller port when SDL reports it and keeps it until it is disconnected; the program's output names the port. Unless disabled with `--control-gamepads-only`, the keyboard also plays controller 1, its buttons combined with controller 1's pad and its arrows winning over that pad's stick. A direct-load program reads controller 1 only. In cartridge mode, an input script plays all four controllers, and a recording records all four. A pad connected while all four ports are taken is not used until it is reconnected. Pads have no deadzone, as in the libretro core, where the frontend owns it. A pad plugged into ports 2–4 can stop the guest in the narrow case `Machine::set_extra_controller` describes, as in the libretro core. |
| State | F5 saves the loaded program's SHA-256 and the core snapshot in the host envelope. F7 restores that envelope. With `--state`, a staged write flushes the whole file before replacing the destination. Without it, F5 uses one in-memory slot. States for another program or with invalid data are rejected. The libretro adapter's serialized state uses the same zero-padded envelope. |

Not provided: configurable keys or buttons, UI, and audio/video synchronisation
beyond host-clock pacing and audio queue steering.

The `--cartridge` diagnostic accepts raw dumps and standard Store/Deflate ZIPs.
A ZIP with one cartridge opens automatically. For several cartridges it prints
numbered choices. Repeat with `--archive-entry NUMBER` to choose one. Explicit
save and Pak paths retain the existing diagnostic behavior.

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

Both final and control screenshots encode the BMP in memory (about four
bytes per window pixel), then sync a sibling file before replacing the
destination. This requires write access to the containing directory.
An existing symlink to a file updates its target. New files on Unix
use mode 0600 subject to the umask. A failure before replacement
leaves the old capture intact.
Other hard links keep the old image. On Unix a directory sync error means
the new capture is visible but its durability is uncertain.

`--input SCRIPT` replaces the keyboard and gamepads with a script, and `--record SCRIPT`
writes the controller input actually used. It does not record F1/F5/F7. A
script line `FIELD 0xBUTTONS X Y` holds that state from field `FIELD` on.
Fields are counted from 0, and `#` starts a comment. Those lines are
controller 1, which starts connected at rest. In cartridge runs, `FIELD none`
disconnects controller 1 until its next state line. For example, `0 none`
followed by `2 0x0000 0 0` leaves it absent for two fields and then reconnects
it at rest. The direct-load diagnostic rejects a disconnect.
`FIELD port P 0xBUTTONS X Y` connects controller `P` (2 to 4)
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

Both `--audio-dump` and `--trace` open live streams at startup. They may be
empty or incomplete if the run fails. Starting a stream replaces an existing
file (following a symlink to its target), so archived hard links retain the
previous run. Replacement requires write access to the file and its parent.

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

The SDL diagnostic boots with 4 MiB by default. Add `--expansion-pak` for
8 MiB, including on reset. Use the same option for replay in this adapter
or in `pinch64 cartridge run` for recordings without controller accessories.
The diagnostic memory choice is independent of the standalone player and
libretro Auto settings.

For homebrew that declares 4 or 16 Kbit EEPROM and expects consecutive
writes to succeed, add `--buffered-eeprom` to `--cartridge`. Each block
commits when its SI reply completes. Other boards refuse that option.
The default keeps the normal EEPROM programming interval. Use a copy of
your save when trying this option. It cannot recover missed writes.

All `observe` replies report `guest_ticks` at the observed boundary.

| Concern | Behaviour |
| --- | --- |
| Save | `--save FILE` is the cartridge's save file, and this adapter is its only writer. An existing file is the committed save at boot; its size must match the image's save board, or boot is refused and the file kept. The file is replaced, through the same staged replacement as state files, at the end of every field whose committed EEPROM, SRAM or FlashRAM bytes differ from the file, and at exit. A save the guest never changes is not written. If a field's write fails, the failure is reported once until a write succeeds, the session continues and the write is retried at the end of each later field (and reported when the file is up to date again). At exit, including an error exit, the save, the clock file and every Controller Pak and Game Boy save file are written if they changed; a write that still fails then fails the session. After a normal end, the trace, audio dump and `--record` file of the fields that ran are still written, with any of their errors reported, before the session fails; after an error exit the `--record` file is not written, and the trace and audio dump are flushed without reporting errors. Retrying a write that blocks (a stalled disk or mount) can slow pacing. A write that fails partway through its data removes its temporary file and keeps the previous save (checked on Linux with a file size limit and bounded tmpfs exhaustion. Separate injected directory sync errors followed replacement and recovered on retry. Removed media remain untested). A killed process leaves the previous or the new whole save (checked on Linux only); power loss and OS crashes, which also depend on the storage stack, are not qualified. Before each write the adapter reads the file and checks that it still holds what this session last read or wrote there. If another program created, replaced or rewrote it, the file is left as it is, this is reported once and again at exit if the `.conflict` file is then current, a control `screenshot` that names the `.conflict` file is refused like one naming another of the session's files, and the session's later writes go to `FILE.conflict` beside it (or `FILE.conflict-2`, and so on, up to `FILE.conflict-1000`, if that exists or names another of the session's files, now or as resolved at boot), so the other program's file is not replaced; the `.conflict` file is checked the same way. Restart the session to use the changed file. A file that another program removed is written again. Linux and Windows desktop sessions coordinate this check and replacement locally as described below. Other writers can still change the file between the check and replacement. Without `--save`, a changed save is reported once and lost at exit. For an image with no recognized save board, an existing file refuses boot and a missing one is reported as unused. |
| Video | Built with `--features rdp`, a paraLLEl-RDP renderer draws guest RDP work and scans out each field start, presented like the diagnostic's image. Without the feature, or when no Vulkan device is usable (reported at start), a guest that draws stops with the core's unsupported-access report. |
| Pacing | Guest time: each request is paced to the nominal 93.75 MHz ticks it retired, so the field rate follows the guest's own VI timing (PAL, PAL-M or NTSC). A blank VI ends each request after `pinch64-host`'s field budget. A halted session retires nothing and waits one nominal 60 Hz period per request. `--frames` counts requests, including blank and halted ones. |
| Controller Pak | `--controller-pak FILE` inserts a Controller Pak in controller 1, with the file as its 32 KiB memory, owned and written like the save file. An existing file must hold exactly 32,768 bytes, or boot is refused and the file kept. A missing file is a new Pak whose memory is all zeros. It holds no file system, so most games that use it report it as unformatted or damaged and offer to initialize it; this adapter does not invent one. `--port-controller-pak PORT=FILE` does the same for controller 2, 3 or 4, and can be repeated, one per controller. Every save, clock and Pak option must name a different file, and a controller takes at most one Pak. Without an option, a controller has no Pak. A Pak answers the guest only while its controller is connected: a gamepad, an input script or a control client puts a controller in ports 2–4. |
| Rumble Pak | `--rumble-pak` inserts a Rumble Pak in controller 1 instead; it holds no data and conflicts with `--controller-pak`. While the guest runs its motor, controller 1's gamepad vibrates at full strength on both of SDL's motors. The request expires after 250 ms and is renewed each field; because it expires, SDL stops the pad when it is closed, on an error exit too. SDL enforces the expiry only when the adapter pumps events, so a stall inside a field does not stop the pad. The pad stops when the guest halts, when F1 or F7 changes the timeline (the next field's motor state decides), and at exit. A pad that cannot vibrate is reported once. The first field whose motor runs without a gamepad in controller 1 is reported. The motor follows the guest when an input script plays controller 1, too. `--port-rumble-pak PORT` inserts a Rumble Pak in controller 2, 3 or 4 and vibrates that controller's gamepad the same way. |
| Clock | For a cartridge with a Joybus real-time clock (an ED header that declares one, or the Dōbutsu no Mori board), `--clock FILE` is its clock file, owned like the save file: 32 bytes in the layout ares uses for `save.rtc` (the three clock blocks, then the big-endian Unix time of the write), so a clock moves between them. A missing file, or one whose time was never written, starts at the local date and time; an existing file counts on by the whole seconds since it was written, unless its control word stops the clock. These corrections happen once, before the first field: in the session the clock counts guest time. A block the guest writes (control or block 1) is written at the end of its field; the time, which counts on, is written at exit, so a killed session loses only that. A missing file is written at the end of the first field. A file of the wrong length is refused and kept. Without the option the clock starts at local time on every launch, and a control or block 1 write by the guest is reported once and not kept (a time it sets is not reported). The option is refused for a cartridge without a clock. A recording names the clock as booted (`clock HEX` in its start, 48 lowercase hexadecimal digits), and a replay boots that clock rather than one corrected for the time now, with or without `--clock`; with `--clock` the file then holds the replayed clock, like a replayed save file, so give a replay a copy. A recording made without a clock, such as one of Dōbutsu no Mori before the clock existed, is refused for a cartridge with one. F5/F7 states include the clock, so a load sets it back to the saved time; F1 keeps it running. |
| Transfer Pak | `--transfer-pak GB_ROM` inserts a Transfer Pak in controller 1 holding the Game Boy or Game Boy Color cartridge of that ROM image (ROM-only, MBC1, MBC2, MBC3 with or without its timer, MBC5, or the Game Boy Camera with its saved photos but no live capture; other mappers are refused). It conflicts with `--controller-pak` and `--rumble-pak`. `--game-boy-save FILE` is that cartridge's save file, owned like the save file: its RAM and, for an MBC3 timer, a 48-byte clock footer in the layout BGB, VBA-M and SameBoy share, so a save moves between them (a 44-byte footer is read too). The timer counts guest time only: the time between sessions does not advance it, and the footer's latched copy and write time are ignored when it is read. A file of RAM alone, as cart readers and some emulators write, is read too and its timer starts at day 0; such a file, or one with a 44-byte footer, is written back in the 48-byte form at its first change. A RAM change is written at the end of its field with the clock; a clock that counted on, or that the guest set without changing RAM, is written only at exit, so a killed session loses it. A file of the wrong length is refused and kept. Without the option a RAM change is reported once and not kept; the clock is not reported. `--port-transfer-pak PORT=GB_ROM` and `--port-game-boy-save PORT=FILE` do the same for controller 2, 3 or 4. A recording names the Game Boy ROM and the save file read at boot: `transfer SHA256 [gbsave SHA256]`, in controller 1's place or after `port P`. |
| Keys | As above. F1 cold-boots the same image with the current committed save and the same Paks in every controller, a Rumble Pak's motor stopped. F5/F7 save and load one in-memory state, which includes the save board and every controller's Pak, so a load also restores all their files at the end of the next field (a Game Boy save whose clock alone differs, at exit). With the renderer attached, a load rebuilds its RDP state and the next field redraws the image. |

If the renderer rebuild fails, the current timeline, save and Controller Paks
stay in place. If the current renderer also fails to rebuild, F7 first retries
that renderer so the current session can resume. A later F7 loads the saved
state. Recording and tracing end before the first request after a renderer
rebuild attempt retires the live renderer. This preserves a replayable prefix
while the current game can continue after recovery.

If an ordinary cartridge, clock, Controller Pak or Game Boy write failed, F7
keeps the current session and saved state intact. Resolve the file error
and let the session retry on a field request before pressing F7 again.
Recovering a stopped renderer is still possible. A successful state load
can rewind ordinary save files. Keep a separate copy before loading if
you want to keep newer progress.

For ordinary save writes on Linux, the SDL diagnostic and the standalone
player take a nonblocking advisory lock before comparing bytes and hold it through
publication. An existing file is locked by inode and checked against its
current name. A first write locks the containing directory and rechecks
absence, so simultaneous first writes in that directory can briefly contend.

On Windows both players exclusively create `.pinch64-publish.lock` beside
the destination for the same interval, including imports. Other saves in
that directory can briefly contend. Windows removes the reservation when
the handle closes. An existing entry blocks writes and is never taken over.
If it persists after all sessions exit, move it aside before retrying.
A symbolic link to a save uses the destination directory for this
reservation. Restore a missing link target before retrying.

A busy destination or a replacement such as a named pipe follows the same
field retry and final error path as a failed write. A different file length
already establishes a conflict. The session reads at most one byte beyond
the expected length when checking a replacement. Keep the session running
until pending writes clear. Check the reported conflict path before restarting. Reverting to a previous guest
value after a failed write still requires a fresh check of the destination.
Keep directories and links stable. Reserve staging names (`FILE.partial`
and `.pinch64-*.partial`) for the writer across all sessions.
This coordination is for local Linux and Windows storage. Other platforms,
external editors and network or synchronized storage do
not share this guarantee.

File outputs must name distinct destinations. Before creating an output, the
diagnostic checks direct names, symbolic links and existing file identities
against the program, replay inputs, restored state, saves, Paks and other
outputs. Give a new output its own path and keep these directories stable
during a run. A control screenshot also checks its destination against the
session's protected paths at request time. A symbolic link to an existing
save, state or recording keeps the link and replaces its target. CLI output paths
with dangling links are refused before opening the file.

The shared writer creates and owns its staging file before writing. An
existing file at the usual `.partial` name is left intact and a fresh sibling
is used, including after a killed process. A staging directory collision
reports a write failure. The complete replacement is synced before rename,
and on Unix the directory is synced afterward. If the final sync fails, the
new bytes may already be visible, but the session reports the write as
unconfirmed. Save retries still write the desired bytes.

The same writer publishes `--record` once at exit in both direct-load and
cartridge runs. If its write fails before replacement, the previous script
stays intact. To replace an existing script, both the file and its containing
directory must allow writes. Other hard links still name the old file.

Existing permission bits are retained. Owner and ACL metadata follow the filesystem's replacement
semantics. Windows crash durability and power-loss coverage remain separate
qualification.

`--input`, `--record` and `--trace` work as in [Automation](#automation) and
[Replay and restore](#replay-and-restore-m1-05), with one field per request
(blank and halted requests included). A recording's `program` line is the
cartridge's canonical SHA-256, so it replays from any dump byte order. Its start
is `start boot` for 4 MiB or `start boot expansion-pak` for 8 MiB.
The next word is `buffered-eeprom` only for a buffered launch. Replay
requires the same EEPROM mode. Then come `save SHA256` for a save file read
at boot, `clock HEX` with a
cartridge clock's three blocks at boot (48 hexadecimal digits; see the Clock
row), optionally followed by `ticks N` for the elapsed guest ticks in a
partial second, and
`pak SHA256` for an inserted Controller Pak's starting memory (a new, all-zero Pak
included), or `rumble` for a Rumble Pak, then `port P pak SHA256` or `port P
rumble` for each of controllers 2–4 that holds a Pak, in port order. A save file that holds a blank board still counts as a save file.
Cartridge and direct-load starts never match, so neither mode replays the
other's recordings, even for the same file. A run replaces the save and Pak
files as the guest writes them, so to replay a recording again, put the starting
files back first; a replay with other files, memory size or accessory choices is
refused. The trace's scanout is the renderer's image at each field start, so it
is `-` without `--features rdp` or a usable Vulkan device. Traces compare only
between runs with the same renderer and device: the renderer writes RDRAM, which
the state digest covers, and without one a guest that draws stops. A reset or
successful state load ends the recording and the trace. `--state`, `--restore` and
`--save-state-at` do not apply to cartridges yet: cartridge states exist only in
memory.

`tests/cartridge.rs` runs the binary through SDL's offscreen video with authored
images booted by libdragon's compatibility IPL3: the save file across three
boots, a session killed eight times (SIGKILL, at spread delays after it is seen
to commit a save, so kills can land during later writes) that always leaves a
whole save the next boot continues from, a save write that fails at every field
and keeps the previous save, one cut short partway through its data by a file
size limit (EFBIG, standing in for a full disk; Linux only) that keeps the
previous save and leaves no temporary file, one that recovers when the blocking
path is removed and keeps the guest's progress, a blocked save and Pak that are
both tried and reported at exit, an error exit that still tries the save, a
refused save size, an unchanged save that is never written, a drawing guest that
is rendered (`--features rdp`, checked on lavapipe) or stops with a report, and
recordings that replay to the same trace from either dump byte order, from a
blank board and from a save file, and are refused with another save. A guest
that counts in its Controller Pak checks the Pak file across five boots, the
`pak` and `save … pak …` identities, a Pak recording refused without its Pak, a
refused Pak size, a Pak file that is also the save file, and `--controller-pak`
without `--cartridge`. A guest that starts a Rumble Pak's motor checks that the
motor reaches the adapter (reported once without a pad), the `rumble` identity
and its refusal without a Rumble Pak or with a Controller Pak, and
`--rumble-pak` without `--cartridge` or with `--controller-pak`. The same
guests, addressed to controller 2 or 3 and with that controller connected by an
input script, check controller 2's own Pak file across boots and its `port 2
pak` identity;
that controller 1's Pak file and an unused controller 3 Pak file are never
written; that a blocked controller 2 Pak file is reported during the fields
and at exit and fails the session; that the recording is refused without
the Pak; refused shared files, duplicate controllers and bad ports; and
controller 3's `port 3 rumble` identity and no-pad report, which neither
controller 1's Rumble Pak nor an unconnected controller 3 gives. Unit tests
drive the vibration requests and an SDL virtual pad, which has no motors. To
check a real input path and its rumble without a physical pad,
[`tools/virtual-gamepad`](../../tools/virtual-gamepad/README.md) creates an
OS-level pad through Linux uinput, plays every mapped input into this binary and
records SDL's force-feedback requests.

## Agent control

### Reproduce a four-port input failure

Build the desktop once from the repository root with the
[desktop prerequisites](#building), then run either case. No external ROM,
controller, save or GPU is required.

```sh
cargo build --locked --release -p pinch64-desktop --bin pinch64-desktop --example four-port-probe
cargo xtask four-ports
cargo xtask four-ports --mismatch
```

The first case should pass (exit 0). The second should fail (exit 1) with
one mismatch at `fields[0].polls[0].bytes`. It expects B, `[64,0,0,0]`, while
port 1 receives A, `[128,0,0,0]`. To reproduce, check out the report's
`source.revision`, build it and run the report's `reproduce` command from
the root in a POSIX shell. `source` names the commit of the checkout that
holds the runner and whether its tracked files differ from it (`dirty`),
or is null outside a Git checkout. Only a published commit with
`dirty: false` can be rebuilt exactly; untracked files are not counted.
Build the binaries from that checkout:
`desktop_sha256` depends on the build path, so it identifies one build,
not a revision.
Use `--bin-dir PATH` for another Cargo output directory containing the
desktop and its `examples` directory.

The [authored controller probe](tests/support/probe.rs) uses the
[libdragon compatibility IPL3](../pinch64-core/tests/fixtures/README.md).
It starts the VI and repeatedly reads all four controllers in one PIF frame.
The client holds south, Start, west and D-pad up on separate SDL virtual pads
for one field and releases all four for the next. The [gamepad mapping](#gamepads)
and the [Joybus button layout](https://n64brew.dev/wiki/Joybus_Protocol?oldid=5942)
give A, Start, B and D-up (high bytes 128, 16, 64 and 8), then four neutral
replies. The low byte and both stick bytes are zero throughout.

Each run starts a cold reference session in a private temporary directory,
unpaced with offscreen video, dummy audio, no persistent media and a separate
control file. The JSON report uses the [case outcomes](../../cases/README.md)
and records build and ROM hashes, backend, SDL readings, mapped input,
per-field guest polls, last acknowledgment and cleanup. This is an adapter
report with no PC trace, audio or video capture. It does not qualify physical
input or presentation. Missing required protocol capabilities are
`unsupported`. A guest field budget or the host deadline gives `timed_out`
with different reasons. Startup or control errors give `error`. All non-pass
outcomes exit 1. `--timeout` bounds each process in seconds (default 60).
Cancellation between replies allows an orderly quit. An interrupted exchange
leaves its result unknown, so the runner closes the connection without another
request. It kills and reaps a stalled or unfinished desktop and removes its
private directory. Check `quit_completed` separately from the exit status.
A matched quit failure with final files leaves `quit_completed` false.
The runner keeps the error and files under `quit_failure` and waits for
the desktop to exit within its original deadline. Forced cleanup has a
separate five-second grace period. If exit cannot be confirmed, the report
includes `cleanup_error` and only reports a status for a confirmed exit.
Check those files for local paths before sharing a report.

### Reproduce a save across cold launches

Use the [same build](#reproduce-a-four-port-input-failure) and run these
commands from the repository root. Each invocation owns a new temporary
directory. It takes no game or save as input.

```sh
cargo xtask four-ports --cold-return
cargo xtask four-ports --cold-return --mismatch
```

The first command should pass (exit 0). The second should fail (exit 1)
with a single mismatch at `launches[1].progress.after_quit.word`.
It deliberately expects 2 where the guest wrote 1. Rebuild the report’s
`source.revision` in a fresh checkout and use the report’s `reproduce` command
to check the failure independently.

`four-port-probe --count-sram` runs the desktop persistence tests’
[SRAM counter](tests/support/mod.rs) once before the same four-port polls.
It reads the first big-endian word by PI DMA, increments it modulo 2³²
and writes it back. An erased 32 KiB board starts at `0xffffffff`, so the
first boot writes 0 and the next writes 1. All remaining bytes stay `0xff`.

Each entry in `launches` covers a fresh reference desktop process and
control endpoint. Check the mounted SRAM digest before stepping, both
fields’ committed files against the live board, the final writer
acknowledgment, `quit_completed`, exit status and the file after exit.
The second process uses the same ordinary `--save` file. It must mount
the first process’s final bytes before any guest input. No checkpoint or
reset is involved. This checks orderly local persistence on the SDL
adapter. Interrupted writes and storage failures have separate
[qualification requirements](../../docs/TESTING.md#agent-control-and-reproduction-qualification).

### Local protocol

`--cartridge --control FILE` lets an agent or a test play the session with
virtual gamepads, without physical controllers. The adapter listens on a
loopback TCP port and writes `{"address", "token", "pid", "protocol"}` to
`FILE` (mode 0600 on Unix) before it creates any other output file. `FILE`
must not exist yet, because another session may own it. The adapter removes
it at exit if it still names this session. A crash or kill leaves it behind;
its `pid` shows whether that session still runs. One client at a time sends JSON
requests, one per line. Each request gets one JSON reply line with `"ok"` and
the request's `"id"`. A failure has `"ok": false` and an `"error"`. A refused
request leaves the session unchanged. A failed `quit` still ends the run.
A request other than `hello` on a new connection or a `hello` with a wrong
token closes the connection. A connection that sends
no `hello` within 5 seconds is closed, so a stray connection cannot hold the
client slot. The token keeps other local processes from driving a session by
accident. It is not a security boundary.

The endpoint file can appear before SDL video initialization fails. The
four-port runner uses `--startup-json` with `--control` and waits for one
flushed stdout line before opening the endpoint. For example:

```json
{"format":"pinch64-desktop-startup","version":1,"outcome":"ready","stage":"control","requests_attempted":0}
```

`ready` means the paused loop can service `hello`. Check capabilities
separately. Guest execution, presentation and audible output are untested
at this point. An initialization error gives `outcome: "error"` and the
stage reached, one of `configuration`, `paths`, `content`, `media` (save, clock or Pak file),
`boot`, `endpoint`, `trace`, `video`, `audio` or `control`. The report omits
paths and endpoint details. Human diagnostics on stderr may contain both.
Invalid command lines exit before reporting. Keep a host deadline and treat
a missing report as unknown readiness. Use the protocol and process exit
status for later errors.

Each pad that the client attaches is an SDL virtual gamepad in the adapter's
own SDL instance. SDL discovers it, [Gamepads](#gamepads) assigns it the
lowest free port and maps it, and each field polls it, as for a physical pad.
The control code only calls SDL's virtual-device setters. Requests name pads
by the client's own pad names. SDL calls every agent pad `Pinch64 agent pad`.
`observe` also reports pads that the client did not attach, such as physical
pads, with their port, SDL state and device path, but control requests never
change or detach them.

The session starts paused. Fields run only inside `step` or `step_at`.
SDL events are pumped even when paused. Pad states hold until changed. A `set`
takes effect at the next field boundary: SDL applies it at the next event
pump, which comes before the next step's first field samples its input. All
pads in one `set` change for the same field. Requests that arrive during a
step wait until it ends, so all of a step's fields see the same pad states.

| Request | Reply |
| --- | --- |
| `{"op":"hello","token":T}` | Must come first. The cartridge's SHA-256, its `start` line (as in recordings), the next `field`, `max_step` (600), `focus` and `ports`. A wrong token closes the connection; a second `hello` is refused. |
| `{"op":"attach","pad":NAME,"port":P}` | Attaches a pad (`NAME`: 1–32 letters, digits, `_` or `-`). The reply comes after SDL has assigned it, with its `port` (1–4). With `port`, a pad that would get another port is detached and refused, so a physical pad never silently moves a test's assignment. A pad that finds all four ports taken, or that SDL does not open as a gamepad (for example because of `SDL_GAMECONTROLLER_IGNORE_DEVICES`), is detached and refused with that reason. |
| `{"op":"detach","pad":NAME}` | Stops the pad's vibration and detaches it. The reply comes after SDL has removed it, with the `port` it freed. By default port 1 retains the keyboard controller. Other freed ports are empty from the next field, including port 1 with `--control-gamepads-only`. |
| `{"op":"set","pads":{NAME:STATE,…}}` | Replaces each named pad's complete state. Other pads keep theirs. All or nothing. |
| `{"op":"release"}` | Sets every pad of this client to neutral. |
| `{"op":"step","fields":N}` | Runs up to N (1–600) fields. See below. |
| `step_at` | Advance only from a specified session, timeline and field. Keep a receipt across reconnects. |
| `{"op":"reset","session":S,"timeline":T,"request":N}` | Cold boot on the specified timeline. Returns a `reset` receipt. See below. |
| `checkpoint` | Replace the control session's in-memory checkpoint at the specified boundary. See below. |
| `restore` | Load the specified checkpoint and start a new timeline. See below. |
| `{"op":"observe"}` | The next `field`, `focus`, `halted` (the last halt, until reset or restore), the last presented `image` serial and `image_field`, each port's `device`, OS `path` (for an OS-level pad, its device node), owning `pad`, `sdl` state and `rumble`, whoever owns the pad (all `null` for an empty port), each of the client's pads' `requested` and `sdl` state, `audio` (see below) and `files` (see below). |
| `{"op":"read_memory","address":A,"length":L}` | `L` (1–4096) bytes of guest physical memory at `A`, as hex, through the core's observation interface. |
| `{"op":"screenshot","path":P}` | Saves the presented image as BMP at the absolute path `P`, replacing any file there, and reports `"capture_stage": "presented_window"` with its `image` serial and `image_field`. Refused before any image was presented. |
| `{"op":"quit"}` | Ends the run and reports final `files` and any shutdown errors. |

Successful `hello`, `observe`, `read_memory` and `screenshot` replies and each
field in a `step` report a session-local `timeline` starting at zero. Resets
and successful state loads advance it, including during a multi-field step.
Saving a slot and a refused load leave it unchanged. Compare observations
within the same session and timeline. After replacement the window goes black,
`image`, `image_field` and the last guest audio field and data become null,
and screenshots are refused until a new image is presented. Field numbers,
image serials and cumulative audio counters continue across timelines.

When `hello.state_digest` is true, `{"op":"observe","state_digest":true}`
also returns `state_digest`, the core's canonical machine SHA-256 in
lowercase hex. At the boundary after a field, compare it with the second
column of that field's `--trace` row. The response names the **next**
field. Omit the flag or set it to false to skip hashing guest memory and
omit the result. Older builds may ignore the flag.

When `hello.save_digests` is true, request
`{"op":"observe","save_digests":true}` before the first step to identify
starting progress or after a restore to check the active media. The
`save_digests` object contains lowercase SHA-256 hashes of the committed
raw bytes in the machine:

- `cartridge` covers the EEPROM, SRAM or FlashRAM, even without a save
  path. It is null without a supported save board. Check
  `cartridge_save_busy` separately for unfinished programming.
- `controller_paks` lists ports 1–4 in order. Each entry covers the
  mounted 32 KiB card, even when its pad is disconnected, or is null
  without a Controller Pak.

Omission or false skips the hashes and the reply field. Clock and
Transfer Pak data are outside their scope. A digest does not confirm a
file write. Immediately after restore, the machine can hold older bytes
than the file on disk. Check `files` for write errors and conflicts.

When `hello.scanout_digest` is true, `{"op":"observe","scanout_digest":true}`
returns `scanout_digest` for the last completed request, with
`"scanout_capture_stage": "renderer_scanout"` and `scanout_field`, the field
it scanned out (`field - 1`, or null with the digest). It matches the
third trace column before window scaling, for example `640x480:` followed
by the lowercase SHA-256 of the row-major XRGB8888 pixels in little-endian
order. JSON null corresponds to `-` or no completed request on this
timeline. A window can still show an older `image` when this value is null.
Omission or false skips the hash and reply field. Request the state and
scanout digests together to compare a restored boundary after the trace
ends. You can include save digests in the same observation.

Use matching builds, content, initial media, renderer and device. Compare
corresponding guest boundaries across a restore using the receipt and guest
ticks, since the field counter keeps advancing. A matching digest alone
does not establish renderer continuation, delivered PCM or durable files.

Images come from three stages. `read_memory` over the framebuffer returns
the guest's bytes in RDRAM at the current request boundary, before any VI
processing (dirty CPU cache lines excluded). `scanout_digest` is the
`renderer_scanout`: the renderer's VI output for the last completed request,
before window scaling, and null when that request produced none. A
`screenshot` reports `"capture_stage": "presented_window"`: the image in
`image_field` drawn into the window at its current size, scaled and
letterboxed, so a resize after the last present changes the BMP's size. That
image can be older than the last request. New stage values may be added; do
not compare digests across stages.

**Check the backend before stepping**

Read `engine` and `renderer` in `hello` or `observe` before sending input.
The CPU is always `reference`.

| `renderer.status` | Meaning |
| --- | --- |
| `attached` | A live `parallel-rdp-vulkan` backend is attached. |
| `not_built` | This desktop build lacks RDP support. |
| `unavailable` | RDP support is built in but no renderer is attached. Check startup diagnostics and `halted`. |
| `recovery_pending` | A failed restore needs renderer recovery. The last frame can still be visible. |

Only an attached renderer reports `backend`, `rdram_imported`, `device`
and its [profile](../../docs/GRAPHICS_STRATEGY.md#device-capability-record).
The profile gives the negotiated device requirements and selected paths.
At the top level, `hello` and `observe` report `timing_contract` (`exact`),
`engine` (CPU) and `rsp_engine`.
The device includes `name` and the numeric Vulkan `api_version`, `vendor_id`,
`device_id`, `device_type`, `driver_id` and `driver_version`. Device type 4
is a CPU implementation. This identifies the guest renderer separately
from SDL window presentation. Check again after a timeline change. A live
device alone does not establish a new image or a running guest. Older
adapters without these fields provide no backend observation.

**Advance once across reconnects**

When `hello.step_at` is true, use `step_at` for input or save work that
must not run twice. The examples below use the
[Rust client](../pinch64-control/src/lib.rs) with a mutable session `s`.
Each uses `?` in a function returning `anyhow::Result<()>`.

```rust
use pinch64_control::Session;
use serde_json::json;
use std::{path::Path, time::Duration};

let mut s = Session::connect(Path::new("session"), Duration::from_secs(60))?;
let state = s.send(json!({"op":"observe"}))?;
let request = match state["last_step"]["request"].as_u64() {
    Some(n) => n.checked_add(1).expect("request IDs exhausted"),
    None => 0,
};
let batch = json!({
    "op":"step_at", "session":state["session"], "timeline":state["timeline"],
    "field":state["field"], "request":request, "fields":2,
});
let reply = s.send(batch.clone())?;
assert_eq!(reply["step"], s.send(json!({"op":"observe"}))?["last_step"]);
```

Keep the entire batch before sending it. All five keys are required.
`fields` has the same 1–600 bound as `step`. The session, timeline and next
field must still match. Use an unsigned 64-bit `request` greater than
every previous accepted `step_at` in this session, including before a
reset or restore. This sequence is independent of reply IDs and other
commands. A refusal leaves the receipt and sequence untouched.

The ordinary step reply gains a compact `step` receipt containing those
five keys plus `ran`, `next_field` and `stop`. A keyboard reset or load
that replaces the timeline stops the batch with `timeline_changed` before
any field runs on the replacement. The receipt identifies the starting
timeline. When the adapter detects a disconnect during a batch, it records
`cancelled` and the executed prefix, possibly zero. Wait for each reply
before sending another command. Pipelining enough data to fill the input
buffer can delay disconnect detection until the batch finishes.
Counts include halted
and no-field requests. Inspect field outcomes separately.

If the reply is lost, reconnect and check `observe` in the same session.
`last_step` starts null and retains only the most recent accepted guarded
batch once it ends. Compare the full batch identity. An identical retry
cannot advance again, even if no fields ran. A later receipt can displace
the evidence. Ordinary `step` has no retry protection and leaves this
receipt alone. Never assume pads survived reconnect, or infer frame
presentation, durable writes or a lost process's outcome from the count.

**Reset and reconnect**

`hello` and `observe` include a public `session` identifier that stays the
same across connections to this run. To restart the same cartridge as with
F1, send the session and timeline you observed and a caller-chosen unsigned
64-bit request number. Here the client uses request 42.

```rust
let state = s.send(json!({"op":"observe"}))?;
let restart = json!({
    "op":"reset", "session":state["session"], "timeline":state["timeline"], "request":42,
});
let reply = s.send(restart.clone())?;
assert!(reply["reset"]["halted"].is_null());
```

A different session or stale timeline is refused without changing the guest.
The adapter processes reset between steps. It keeps committed save bytes,
Paks, the state slot and connected pad state, stops replay recording and
tracing as for F1, and remains paused. The reply reports an applied reset.
Check `halted` before continuing because the new renderer can fail to start.

`observe.last_reset` is null until a control reset completes. It retains the
most recent control reset receipt across reconnects, including `session`,
`request`, the new `timeline`, the next `field`, `guest_ticks` and `halted`
at that boundary. Keyboard commands do not replace the receipt. After an
uncertain reply, compare session, request and expected successor timeline.
Retry only the original arguments. They can apply at most once. A newer
receipt can leave the older result unknown. Recheck the current timeline
before attributing later observations to that reset.

**Replay from a live checkpoint**

Use an isolated profile. A restore rewinds the cartridge and mounted media
as F7 does. The next field or exit can write that older progress to disk.
Keep copies of saves and Paks you want to retain.

`hello.checkpoints` advertises the commands. One in-memory control slot
survives reconnects and resets until replaced or the process exits.
F5 and F7 use a separate slot. Check the renderer and halt status separately.
The comparison below requires `hello.state_digest` and unchanged input.
A successful capture from a session without a renderer does not establish
rendered continuation.

```rust
fn boundary(s: &mut Session, op: &str, request: u64) -> anyhow::Result<serde_json::Value> {
    let state = s.send(json!({"op":"observe"}))?;
    let revision = state["checkpoint"]["revision"].as_u64().unwrap_or(0);
    Ok(json!({
        "op":op, "session":state["session"], "timeline":state["timeline"],
        "field":state["field"], "revision":revision, "request":request,
    }))
}

let capture = boundary(&mut s, "checkpoint", 11)?;
let saved = s.send(capture.clone())?;
let first = s.send(json!({"op":"step","fields":4}))?;
assert!(first["stop"] == "fields" && first["ran"] == 4);
let expected = s.send(json!({"op":"observe","state_digest":true}))?;
let load = boundary(&mut s, "restore", 12)?;
assert_eq!(load["revision"], saved["checkpoint"]["revision"]);
let restored = s.send(load.clone())?;
assert_eq!(restored["restore"]["guest_ticks"], saved["checkpoint"]["guest_ticks"]);
let again = s.send(json!({"op":"step","fields":4}))?;
assert!(again["stop"] == "fields" && again["ran"] == 4);
let actual = s.send(json!({"op":"observe","state_digest":true}))?;
assert_eq!(actual["guest_ticks"], expected["guest_ticks"]);
assert_eq!(actual["state_digest"], expected["state_digest"]);
```

Both operations require the current session, timeline, next field and
slot revision plus a caller-selected unsigned 64-bit request number.
A capture increments the revision and leaves the guest paused and unchanged.
If the renderer cannot supply a continuation, capture fails and keeps the
prior slot. Restore refuses an empty slot or a pending save write. On
success it keeps the revision, advances the timeline, stops replay capture,
clears stale output and starts fresh native execution counters. Host input
stays live. Supply the same input again when repeating a sequence.

`observe.checkpoint` and `observe.last_restore` start null. They retain the
most recent successful capture and restore receipts with the session,
request, revision, field, timeline and guest ticks at completion. Restore
also reports `halted`. After a lost reply check these receipts before
continuing. Retry with the original arguments only. The previous revision
or timeline cannot apply twice. A later success can replace a receipt.

A pad `STATE` names the held buttons by position and gives axes in SDL's
gamepad ranges. Anything not named is released or centered:
`{"buttons":["south","start"],"left_x":32767,"left_y":-32768,"left_trigger":16385}`.
The buttons are `south`, `east`, `west`, `north`, `back`, `guide`, `start`,
`left_stick`, `right_stick`, `left_shoulder`, `right_shoulder`, `dpad_up`,
`dpad_down`, `dpad_left` and `dpad_right`. Sticks (`left_x`, `left_y`,
`right_x`, `right_y`) run from −32768 to 32767 with **positive Y down**, as SDL
reports them. The N64 stick is up-positive (see [Gamepads](#gamepads)).
Triggers (`left_trigger`, `right_trigger`) run from 0 to 32767. A virtual
pad's axes are raw joystick axes, and SDL's gamepad mapping rescales a raw
trigger (raw 0 reads as half pressed). So the control code sends the raw value
that SDL maps to the requested trigger value. Each step reports what SDL
actually read.

A `step` reply has `stop`, `ran`, `next_field` and one entry per field run:

- `field`, and `outcome`: `field` when a VI field started, `no_field` when the
  VI was blank, or `halted`, with the `halt`;
- `image`: the serial of the new image that the field presented, or `null`. A
  screenshot with an older serial is stale;
- `audio_pressure`: SDL stream input frames `queued_frames` sampled for
  queue steering before the first PCM batch and `period_frames` for this
  field at 48 kHz, rounded
  up. `imminent` means draining one such period would leave fewer than 16
  frames, including an already dry queue. This estimates the margin for
  another field before adding this batch. Later batches do not replace it.
  The sample is `null` without pacing, on startup or resume, for requests
  without a VI field or PCM, after silence, or without a measurable running stream.
  A final request can have this entry even without a subsequent sleep.
- `pacing`: the scheduling decision after the host present call and before
  sending the reply. `period_ns` follows the guest ticks for this request
  (one nominal 60 Hz interval if halted without advancing). `delay_ns` is the
  remaining time until the deadline and `late_ns` is the lag before any
  schedule restart. `rebased` means the lag exceeded sixteen periods, at most 267 ms. `resumed`
  marks a fresh schedule at startup, after the adapter waited for commands,
  or after a timeline change. Paused time does not count as overload.
  Back-to-back requests can share the schedule. Reply processing uses part
  of the delay. These values do not measure actual sleep or display latency.
  With `--no-pacing` or on the last request at a frame or recording limit,
  the entry is `null`;
- `focus`;
- `pads`: each pad's `port` and the `sdl` state read just before the field
  sampled its input;
- `ports`: the controller state offered to each N64 port, as
  `{"buttons":"0x8000","x":0,"y":0}`, or `null` for an empty port;
- `polls`: when `hello.controller_polls` is true, four entries in port order.
  Each gives the last successful controller poll during this request, or
  `null` if the guest did not poll a connected controller on that port.
  For example, `{"guest_ticks":12345,"bytes":[128,0,247]}` records the
  RD64B issue time and the three bytes received by the PIF (A held, X −9
  after recentering, Y not requested). A timeout suffix is excluded.
  This records sampling, not whether the game used the reply;
- `rumble`: for each port with a pad, `on` (the adapter asked SDL to vibrate
  it) and `refused` (SDL refused the last request);
- `files`: each file the session writes, after this field's writes (see
  below);
- `audio`: the guest PCM that the field's request produced, before any host
  processing: `frames`, `incomplete` (the capture lost frames), and one
  `segments` entry per AI rate the guest used, in order, with its `frames`,
  `clock_hz` and `clocks_per_sample`. A silent request has no segments.

`observe.last_polls` holds the latest request’s `field` and the same four
entries under `ports`. It is `null` before the first request and after
a reset or restore until the next request.

`observe` reports `audio` by stage, so a silent guest and a starved host
output are told apart:

- `guest`: the last request run (`field`), its PCM (`last`, as in a step;
  its `incomplete` covers only that request), and `total_frames` captured
  since the adapter started, which excludes any frames a capture lost;
- `host`: the 48 kHz output stream that guest PCM is resampled into. `output`
  is `unopened` until the guest first produces PCM, then `open`, or
  `unavailable` when no output could be opened. `queued_frames` is what SDL
  holds that the device has not taken yet (`null` without a stream or when SDL
  cannot say); `target_frames` and `max_frames` are the queue target and
  bound. Counters since the adapter started: `written_frames` queued,
  `silence_frames` of them silence that brought a starting or restarting
  queue to the target, `underruns` and `dropped_frames` as the Audio row
  above defines them, `failed_writes`, writes SDL refused whose output
  was lost, `devices_removed`, playback devices SDL reported removed, and
  `outputs_lost`, open streams discarded on device or service loss.
  Reopening can still fail. `playback_devices` counts playback devices at the last
  device event, using SDL’s current list when available. This count resets
  when the desktop releases a lost service. SDL lists each device
  present at startup, and a driver without enumeration lists one default.
  Underruns are checked per delivery to SDL, one per AI rate a request
  used, so a request that changed rate can count twice. `resume_underruns`
  counts the subset on the first delivery after waiting for control input.
  This includes unpaced steps. Subtract it to exclude those transitions.
  A dry queue on resume may have drained before or during the pause, or
  while running the first request. The counter does not assign a cause.

These are the desktop's own counters, read without waiting on the device.
They show delivery to SDL, not what reached the speakers: under SDL's `dummy`
or `disk` drivers, or without pacing, they do not qualify real-time audio.

`cartridge_save_busy` in `observe`, each field of a step and the completed
`quit` reply reports an accepted EEPROM or FlashRAM operation still in
progress. This is separate from host file errors. To retain that write,
step the running guest until the flag clears before quitting. Check for a
halt and bound the wait. The flag does not cover earlier command setup or
predict future writes. Older adapters omit it. Exit never advances guest
time to finish a write. A true flag at exit means the unfinished operation
was lost, even if `quit` succeeded. The adapter also warns on stderr.

The same replies include `eeprom_activity`, or `null` without EEPROM.
Older adapters omit it. These counts cover Joybus commands since the last
cold boot or reset, including any retries. Loading a checkpoint keeps them.

- `writes_accepted` counts writes that started programming, including one
  still in progress.
- `writes_busy` counts writes rejected during programming.
- `reads_busy` counts reads that returned erased bytes during programming.

The desktop warns once per session on stderr when a read or write finds
the EEPROM busy. The game may retry. Even when `cartridge_save_busy` is
false and the file was written successfully, check the saved progress
after a cold launch.

`files` lists each file this session writes, in order: the `--save` file
(`"file": "save"`), then the `--clock` file (`"file": "clock"`), then each Controller Pak or Game Boy save file by its
controller (`controller_pak_1` to `controller_pak_4`, `game_boy_save_1` to
`game_boy_save_4`), with its `path` (as displayed, since a path need not be
UTF-8), `error` and `conflict`. `conflict` is `null`, or the `.conflict` file
the session writes instead once another program changed the file (see the Save
row above); `error` then describes writes to, or checks of, that file. `error`
is the last failed write or check, or `null` when no write is pending.
A new file is written only at the first change. The adapter updates status
at each field boundary and at exit. After F7 loads a state, status can be
stale until the next field. A failed write is retried after each later field.
The error clears when the write succeeds or the guest puts back the bytes
confirmed on disk. Files the session cannot write, such as a save without
`--save` or for an image with no save board, are omitted.

At exit the adapter rechecks files it wrote, including diverted files,
even if the guest has made no further changes. A missing output is written
again. Files only read at boot are left alone. A step reports the status
when it was answered. If the run ends inside that step, the reply includes
the exit checks and writes. Otherwise a later edit or lock can cause a new
`conflict` path or `error` even after a clean step. Check the final `quit`
reply when ending a paused session.

`stop` is `fields` when all N fields ran, `halted` when the guest stopped,
`frames` when `--frames` ended the run, and `quit` when the window was closed.
The frame limit takes precedence if the final field also completes the step
or halts the guest. The field itself still reports any halt.
By default the keyboard keeps port 1 connected. Ports 2–4 are empty
without a pad. Add `--control-gamepads-only` to let port 1 be empty too.
This disables keyboard gameplay input for the session and keeps emulator
shortcuts active. Both `hello` and `observe` report `keyboard_controller`
(true by default, false in this mode). Older builds omit the field.

To exercise only controller 3 on a host with no other pads, use this mode,
attach pads in order to 1, 2 and 3, then detach the first two before
stepping. The optional `port` on attach checks the assignment. It cannot
skip a lower free port. Check the resulting `step` reply before replay.
A connected neutral pad (`0x0000 0 0`) and an empty port
(`null`) are different to the guest.

When `hello` reports `"quit_completion": true`, the `quit` reply comes after
the exit writes, trace and audio dump flushes, recording write, pad release
and control file cleanup attempt. Playback drain is best effort and skipped
on unbounded quit. The reply includes final `files` even on failure.
If a write or flush fails, the reply
has `"ok": false` and an `error` describing the failures. The run has ended
and `cargo xtask control` prints that completed reply before exiting with
an error. In Rust, `err.downcast_ref::<pinch64_control::Refused>()`
returns a matching failure with its `reply`. If `s.pending()` is true, drop
the session without sending further requests, including `quit`. Allow time
for storage in the client timeout. A lost reply leaves the outcome unknown.
Supervisors should still wait for the process and check its exit status.
Older adapters without this flag acknowledge only receipt of `quit`.

When the client disconnects, sends `quit`, or the run ends, its pads are
released, their vibration is stopped and their virtual devices are detached.
When the run ends normally, a step in progress is answered with its `stop` after
the save and Controller Paks are written (a failed write does not change its
`stop`, is reported in its `files`, and fails the session afterwards), and an
attach or detach waiting for SDL is cancelled and answered with an error. An error
that interrupts field execution can close the connection without a reply.
When the client disconnects, a step in progress or a waiting attach or
detach is cancelled. Closing the connection is how a client cancels,
so a client keeps its sending side open
until its last reply: requests not yet answered when it closes, or half-closes,
may not run. Another client can then connect. The session never touches pads
that it did not attach. SDL virtual pads exist only inside the process that made
them, so concurrent sessions cannot see each other's pads. Each session needs
its own `--control` file. Give each its own `--save`, `--controller-pak` and
`--port-controller-pak` files too.

SDL ignores gamepad input while the window lacks keyboard focus, for physical
and virtual pads alike. This policy is unchanged. Steps and `observe` report
`focus`. Under the offscreen video driver the window always has focus. To
drive a visible window in the background, start the session with SDL's own
`SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS=1`.

What each kind of evidence shows:

| Evidence | Covers | Does not cover |
| --- | --- | --- |
| Control replies (`pads.*.sdl`, `ports`) with the client's SDL virtual pads | Host-controller input through SDL: discovery, port assignment, mapping and polling | The OS device path and physical pads |
| `--record` under `--control` | The mapped N64 input per field, which `--input` replays to the same `--trace` | Host input: a replay bypasses SDL pads |
| `read_memory`, `--trace`, `scanout_digest` | What the guest read and did: RDRAM bytes, and the renderer's scanout before window scaling | Window presentation |
| `screenshot` (`presented_window`) | The presented image drawn into the window | Unscaled guest pixels; what the display or compositor showed |
| Step and `observe` `audio` | Guest PCM per request, and delivery into the SDL output stream | What the device played; real-time audio health under SDL's `dummy` or `disk` drivers or without pacing |
| [`tools/virtual-gamepad`](../../tools/virtual-gamepad/README.md) (Linux uinput) | The OS-visible device path: `verify` for controller 1 and rumble, `ports` for four pads through a `--control` session | Other frontends such as RetroArch, other OSes |

Rumble: with `--rumble-pak` or `--port-rumble-pak`, steps report, per port,
whether the adapter asked SDL to vibrate that controller's pad. An SDL virtual pad has no motors, so SDL refuses
(`refused: true`). This is evidence that the software requested vibration,
not that anything vibrated. SDL can report a virtual pad's rumble to a
callback, but the pinned `sdl3` 0.23 bindings do not expose it, and this crate
forbids unsafe code, so the callback is not used.

Use the four-port example built above to generate a cartridge that
starts one motor, then stops it through a guest write during play.
In a POSIX shell with no physical pads attached, select the same port
for the guest and the adapter. Offscreen video keeps the player focused
while you use the control terminal.

```sh
target/release/examples/four-port-probe --rumble-port 3 > target/rumble3.z64
SDL_VIDEO_DRIVER=offscreen SDL_RENDER_DRIVER=software SDL_AUDIO_DRIVER=dummy \
target/release/pinch64-desktop --cartridge --port-rumble-pak 3 --control target/rumble-session target/rumble3.z64
```

In a second terminal at the repository root, run the control client.
The second field should show only port 3 requesting vibration. N64 A +
Start (south + Start by default) on port 1 leaves it on. The same chord
on port 3 stops it by the final field. The guest continues polling all
four controllers and leaves the motor off until reboot. With no
`--rumble-port` the example still emits the original no-motor cartridge.

```sh
cargo xtask control target/rumble-session run - <<'EOF'
{"op":"attach","pad":"p1","port":1}
{"op":"attach","pad":"p2","port":2}
{"op":"attach","pad":"p3","port":3}
{"op":"step","fields":2}
{"op":"set","pads":{"p1":{"buttons":["south","start"]}}}
{"op":"step","fields":2}
{"op":"set","pads":{"p3":{"buttons":["south","start"]}}}
{"op":"step","fields":2}
{"op":"quit"}
EOF
```

`cargo xtask control FILE run SCENARIO` reads one JSON request per
line from a file or from stdin (`-`), skipping blank lines and `#` comments.
It supplies request IDs, prints the `hello` reply and each following reply,
and stops at `quit` or the first refusal. Closing the session releases its
pads. The [client](../pinch64-control/src/lib.rs) needs no SDL build.
Use `cargo xtask control FILE --timeout 90 run SCENARIO` to change the
60-second limit for connection and for each complete request and reply.
The endpoint must be a regular file of at most 64 KiB.
`cargo xtask control FILE wait` only waits for the endpoint and prints
its contents, **including the private token**. Keep that output local.

For example, save this scenario as `scenario.jsonl`.

```text
{"op":"attach","pad":"p1","port":1}
{"op":"attach","pad":"p2","port":2}
{"op":"set","pads":{"p1":{"buttons":["start"]},"p2":{"left_x":-32768}}}
{"op":"step","fields":2}
{"op":"release"}
{"op":"step","fields":60}
{"op":"quit"}
```

```bash
SDL_VIDEO_DRIVER=offscreen SDL_AUDIO_DRIVER=dummy cargo run --locked -p pinch64-desktop -- --cartridge --no-pacing --control "${TMPDIR:-/tmp}/p64.control" --record "${TMPDIR:-/tmp}/p64.script" game.z64 &
cargo xtask control "${TMPDIR:-/tmp}/p64.control" run scenario.jsonl
```

`tests/control.rs` drives the binary over this protocol. Its guest reads all
four controllers into RDRAM in a loop. The expected bytes come from the
Joybus controller layout and the table above, not from the mapping code. The
tests check:

- four pads with different buttons, diagonals, partial sticks, the trigger and
  right-stick thresholds and unmapped buttons, in step replies and in what the
  guest read; states that hold across fields; `release`;
- validation and atomic refusal, and a taken port that is refused instead of
  moved;
- unplugging a pad while its button is held, and a new pad that takes the
  lowest free port as a connected, neutral controller;
- a client that disconnects in the middle of a step and leaves no pads or held
  input, two concurrent sessions, and stray connections that send junk, no
  `hello`, or a request before `hello`;
- a recording made under control that replays to the same trace;
- Rumble Pak requests that reach only their own controller's pad, for
  `--rumble-pak` and for `--port-rumble-pak` on ports 2–4;
- the `halted` and `frames` stop reasons, or with `--features rdp` a
  screenshot of the rendered field.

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
its [native setup](../../.github/actions/native-setup/action.yml). See
[dependencies](../../docs/DEPENDENCIES.md#cargo-graph) for the native inputs
and licenses.
