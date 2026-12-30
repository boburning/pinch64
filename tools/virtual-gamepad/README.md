# Virtual gamepad

[`cargo xtask vpad`](../../crates/pinch64-control/src/vpad) checks
`pinch64-desktop`'s gamepad input and Rumble Pak vibration without a
physical pad. It creates a gamepad at OS level through
Linux uinput, so SDL opens it through its ordinary evdev path, the same way it
opens a USB pad. CI's SDL virtual joystick bypasses that path and has no motors.
The Rust tool uses the workspace toolchain and the public diagnostic
inputs below. It needs no private files.

The kernel sees the pad with the identity that the `xpad` driver gives a wired
Xbox 360 pad: USB `045e:028e`, version `0x0114`, the same buttons and axes
(without xpad's fuzz and flat values, which SDL does not use by default), and
`FF_RUMBLE`. SDL therefore maps it with its own controller database entry,
names it "Xbox 360 Controller", and vibrates it through the force-feedback
calls it uses for the physical pad. The tool answers those calls (the kernel's
`UI_BEGIN_FF_UPLOAD`, `UI_BEGIN_FF_ERASE` and `EV_FF` plays) and records each
one.

## What `verify` checks

The run sets `SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT=0x045e/0x028e`, so pads
with other identities stay out. A physical Xbox 360 pad would still be opened
and could take controller 1, so `check` warns when one is connected. It uses
SDL's offscreen video unless you pass `--window`, and the dummy audio driver
unless `SDL_AUDIO_DRIVER` is already set.

**Input.** This phase runs the direct-load diagnostic
[`cases/m1-input-video-audio`](../../cases/m1-input-video-audio/README.md) with
`--record` and `--trace`. After stderr reports `... is controller 1`, the tool
steps through 23 pad states. Each state holds for `--hold` seconds (0.5 by
default). Then it sends SIGINT, which SDL turns into its quit event. The states
cover these inputs:
- every mapped button, the D-pad and both triggers;
- the right stick toward each C button;
- two left-stick positions;
- a chord;
- three unmapped inputs (Xbox Y, Back and the right trigger) and a left trigger
  below half travel.

Each run must write a fresh recording and trace, even when reusing
`--out`. The tool checks both files after shutdown.
- The recording's controller states, with consecutive repeats collapsed, equal
  the expected sequence. The tool derives that sequence from the [desktop
  gamepad table](../../crates/pinch64-desktop/README.md#gamepads) ("the high
  byte of SDL's value, with Y negated first"), not from the adapter's code, so a
  negative byte is the floor of the value divided by 256. Each stick value lies
  in the middle of its byte, so SDL's axis rescaling cannot move it into the
  next byte.
- The guest reacts. The diagnostic fills its top-left quadrant with `buttons |
  1`. For every recorded button state, the trace shows the scanout digest that
  the M1 README's region table predicts for it. The scanout must appear while
  the state is held or within two fields after it.

**Rumble.** This phase boots a cartridge image whose guest starts a Rumble Pak
motor, with `--cartridge --rumble-pak` for `--rumble-frames` fields (120 by
default). The checks:
- stderr names controller 1, the run exits cleanly, and stderr contains neither
  "cannot vibrate" nor "has no gamepad to vibrate";
- SDL uploads an accepted `FF_RUMBLE` effect with both magnitudes at
  `0xffff` and plays that same effect at full strength. A replacement
  upload or erasure invalidates the earlier upload. The tool must observe
  full-strength vibration while the guest runs.
- the pad is stopped through SDL before its event node closes: SDL uploads
  an accepted zero-magnitude update for each played effect after its last
  non-zero play and before that effect is erased. This rules out a pad left to the kernel, which stops and erases
  every effect when a process closes the node, as after a crash or a kill. It
  does not separate the desktop's own stop from SDL's close, which also stops
  a pad with a pending rumble request;
- no non-zero effect plays after the desktop exits, and the tool's
  force-feedback thread did not fail. A failed thread would leave SDL's next
  upload waiting for the kernel's timeout.

The tool waits up to 10 seconds for a readable and writable event node.
`--timeout` bounds each wait for SDL controller discovery and process
exit (default 30 seconds). Increase it when checking a slow build or
many `--rumble-frames`. The hold interval is separate.

`report.json` in `--out` (default `target/virtual-gamepad`) holds each check
and its outcome, the commands that ran, the desktop's stderr, the recorded and
expected states, and the force-feedback log. The tool exits 0 only when every
check passes. The release build ran about 18 fields per second offscreen on
the owner's PC under WSL 2, so a 0.5 s hold covers about nine fields. If a
slower build or host samples fewer states than the tool applied, `verify`
prints a hint. Use a release build or a longer `--hold`.

## Setup

The tool needs read and write access to `/dev/uinput`, and the `evdev` module
for the `/dev/input/event*` node that SDL opens. `cargo xtask vpad check` reports
which one is missing. This is one-time root setup for a Linux or WSL 2 development
machine:

```bash
printf 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660"\n' | sudo tee /etc/udev/rules.d/70-pinch64-uinput.rules
printf 'uinput\nevdev\n' | sudo tee /etc/modules-load.d/pinch64-uinput.conf
sudo modprobe uinput && sudo modprobe evdev
sudo usermod -aG input "$USER"
```

Then log in again, or run the tool under `sg input -c '...'`. Members of `input`
can read every input device on the machine, including keyboards. Write access to
`/dev/uinput` also lets any process of that user create a keyboard or mouse and
inject input into the session. On a shared desktop, prefer a narrower rule, such
as a dedicated group that only owns `/dev/uinput` and the virtual pad's event
node. In the WSL 2 kernel, `uinput` and `evdev` are modules that do not load by
default. Until `uinput` loads, `/dev/uinput` is only a placeholder node and udev
does not apply the rule. That is why the setup loads both modules at boot. On
WSL 2, the udev rule and `modules-load.d` take effect only with systemd enabled
(`systemd=true` under `[boot]` in `/etc/wsl.conf`). SDL's build packages are the
package list in the CI [native setup](../../.github/actions/native-setup/action.yml).

## Run

```bash
cargo build --locked --release -p pinch64-desktop --bin pinch64-desktop --example four-port-probe
target/release/examples/four-port-probe --rumble-port 1 > target/rumble1.z64
target/release/examples/four-port-probe > target/still.z64
cargo xtask vpad verify \
    --desktop target/release/pinch64-desktop \
    --rumble-image target/rumble1.z64
```

Run it from the repository root: the `--program` and `--out` defaults are
relative paths. Debug builds run the guest too slowly for the default `--hold`.
The [authored probe](../../crates/pinch64-desktop/tests/support/probe.rs)
starts the selected motor and polls all four controllers. On the selected
port, pressing N64 A + Start together with no other buttons stops the motor
until reboot. The no-argument probe (`target/still.z64`) never starts it.
Passing it as `--rumble-image` is a negative control: the four vibration checks
must fail.

## Four pads: `ports`

`cargo xtask vpad ports` checks controllers 1–4 through the OS device path.
It drives a paused
[`--control`](../../crates/pinch64-desktop/README.md#agent-control) session and
waits, with a bounded `--timeout` (30 s by default), for the session's own
observations before each step. It uses the same
[Rust control client](../../crates/pinch64-control/src/lib.rs) as
`cargo xtask control`.

```bash
cargo xtask vpad ports \
    --desktop target/release/pinch64-desktop \
    --image target/rumble1.z64
```

The image above starts the motor on controller 1. To check another
port, generate the matching probes and select the same port for the guest
and the adapter. Keep separate reports for each run.

```bash
for port in 2 3 4; do
    target/release/examples/four-port-probe --rumble-port "$port" > "target/rumble$port.z64" || exit 1
    cargo xtask vpad ports \
        --desktop target/release/pinch64-desktop --rumble-port "$port" \
        --image "target/rumble$port.z64" \
        --out "target/virtual-gamepad/port-$port" || exit 1
done
```

It refuses to run while another device with the pad's identity is connected,
because the desktop would open that one too. For the same reason, run one
`ports` at a time on a host. Each pad gets a name with the tool's process id.
The checks:
- the kernel publishes each of four pads as a `/dev/input/event*` node before
  any input is sent, and the session reports each node (`path`) on its own
  port;
- a button pressed on one pad reads on that pad's port only;
- in four rounds, every pad takes a different player's state (buttons, Z, a
  C button, D-pad, stick positions). SDL must report each state on its port
  before the tool steps one field. Then each N64 port must receive the state
  that the [desktop gamepad table](../../crates/pinch64-desktop/README.md#gamepads)
  gives, so every player's state passes through every port;
- only the selected controller reports an active motor, SDL accepts the
  request and the corresponding pad plays a non-zero effect. No other pad,
  including the unplugged one and its replacement, gets a feedback request.
- unplugging port 2's pad with A held empties that port, and its replacement
  is connected and neutral. When testing port 2 rumble, port 3 is unplugged
  instead so the selected motor stays connected through exit.
- the run exits cleanly. Each played effect receives an accepted zero update
  after its last non-zero play and before erasure. SDL expiry can also
  send zeros, so this cannot distinguish expiry from an explicit stop.

`ports-report.json` in `--out` holds the checks, each pad's node and port,
every round's received and expected states, the selected rumble port, the
last available motor check reply, each pad's feedback log, the desktop's stderr and any
error. The tool writes it whatever stops the run, a single Ctrl+C included, and
closes every pad it created. Keep reports local because stderr can include
paths. The earlier Python runner passed every check in two runs at 6675803
on the owner's PC (WSL 2, kernel 6.18.58.1, Ubuntu 24.04).

`cargo xtask vpad serve` keeps a pad connected and prints each rumble
request until Ctrl+C. Use it for manual sessions, for example a game
with `--rumble-pak` in a window.

## Scope

`cargo test --locked -p pinch64-control` on Linux checks synthetic pad
events, discovery order, hotplug, signed stick values, trace windows and
feedback including effect ID reuse. These checks require neither SDL nor
device access. Use `verify` and `ports` above for OS routing evidence.
If the initial uinput or evdev check fails, `check` exits 1 and `verify`,
`ports` and `serve` exit 2. The `ports` command also exits 2 if it cannot
rule out conflicting devices. After these checks, failures such as an
unreadable event node or expired discovery deadline exit 1.

A successful run through Linux uinput qualifies SDL's evdev joystick and
force-feedback path with an xpad-style pad on the host where it runs.
It does not show that a particular
physical pad or a Windows or macOS input stack works. On Windows the
equivalent would be a virtual XInput pad through the ViGEmBus driver, for
example with the `vgamepad` package. That needs an administrator driver
install and is not part of this tool. Each `ports` run exercises one
Rumble Pak with four pads. Neither command drives another frontend such as
RetroArch yet.

The per-field `ports` in a step reply are the adapter's controller states as
handed to the core for that field, not what the guest read; the
[control tests](../../crates/pinch64-desktop/tests/control.rs) check guest reads
with a probe ROM.
