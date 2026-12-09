# Virtual gamepad

[`vpad.py`](vpad.py) checks `pinch64-desktop`'s gamepad input and Rumble Pak
vibration without a physical pad. It creates a gamepad at OS level through
Linux uinput, so SDL opens it through its ordinary evdev path, the same way it
opens a USB pad. CI's SDL virtual joystick bypasses that path and has no motors.
The tool needs only the Python 3 standard library. It uses no ROM and no
private file.

The kernel sees the pad with the identity that the `xpad` driver gives a wired
Xbox 360 pad: USB `045e:028e`, version `0x0114`, the same buttons and axes,
and `FF_RUMBLE`. SDL therefore maps it with its own controller database entry,
names it "Xbox 360 Controller", and vibrates it through the force-feedback
calls it uses for the physical pad. The tool answers those calls (the kernel's
`UI_BEGIN_FF_UPLOAD`, `UI_BEGIN_FF_ERASE` and `EV_FF` plays) and records each
one.

## What `verify` checks

The run sets `SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT=0x045e/0x028e`, so other
pads stay out. It uses SDL's offscreen video unless you pass `--window`, and
the dummy audio driver unless `SDL_AUDIO_DRIVER` is already set.

**Input.** This phase runs the direct-load diagnostic
[`cases/m1-input-video-audio`](../../cases/m1-input-video-audio/README.md) with
`--record` and `--trace`. After stderr reports `... is controller 1`, the tool
steps through 23 pad states. Each state holds for `--hold` seconds (0.25 by
default). Then it sends SIGINT, which SDL turns into its quit event. The states
cover these inputs:
- every mapped button, the D-pad and both triggers;
- the right stick toward each C button;
- two left-stick positions;
- a chord;
- three unmapped inputs (Xbox Y, Back and the right trigger) and a left trigger
  below half travel.

The checks:
- The recording's controller states, with consecutive repeats collapsed, equal
  the expected sequence. The tool derives that sequence from the
  [desktop gamepad table](../../crates/pinch64-desktop/README.md#gamepads)
  ("high byte of SDL's value, up is +Y"), not from the adapter's code. Each
  stick value lies in the middle of its byte, so SDL's axis rescaling cannot
  move it into the next byte.
- The guest reacts. The diagnostic fills its top-left quadrant with
  `buttons | 1`. For every recorded button state, the trace shows the scanout
  digest that the M1 README's region table predicts for it. The scanout must
  appear while the state is held or within two fields after it.

**Rumble.** This phase boots a cartridge image whose guest starts a Rumble Pak
motor, with `--cartridge --rumble-pak` for `--rumble-frames` fields (120 by
default). The checks:
- stderr names controller 1, the run exits cleanly, and stderr contains neither
  "cannot vibrate" nor "has no gamepad to vibrate";
- SDL uploads a `FF_RUMBLE` effect with both magnitudes at `0xffff`, plays it,
  and the pad vibrates while the guest runs;
- no non-zero effect plays after the desktop exits.

`report.json` in `--out` (default `target/virtual-gamepad`) holds each check
and its outcome, the commands that ran, the desktop's stderr, the recorded and
expected states, and the force-feedback log. The tool exits 0 only when every
check passes. If a slow build samples fewer states than the tool applied,
`verify` prints a hint. Use a release build or a longer `--hold`.

## Setup

The tool needs read and write access to `/dev/uinput`, and the `evdev` module
for the `/dev/input/event*` node that SDL opens. `vpad.py check` reports which
one is missing. This is one-time root setup for a Linux or WSL 2 development
machine:

```bash
printf 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660"\n' | sudo tee /etc/udev/rules.d/70-pinch64-uinput.rules
printf 'uinput\nevdev\n' | sudo tee /etc/modules-load.d/pinch64-uinput.conf
sudo modprobe uinput && sudo modprobe evdev
sudo usermod -aG input "$USER"
```

Then log in again, or run the tool under `sg input -c '...'`. Members of
`input` can read every input device on the machine, including keyboards. On a
shared desktop, prefer a narrower rule. In the WSL 2 kernel, `uinput` and
`evdev` are modules that do not load by default. Until `uinput` loads,
`/dev/uinput` is only a placeholder node and udev does not apply the rule.
That is why the setup loads both modules at boot. SDL's build packages are the
`Required` list in [`ci.yml`](../../.github/workflows/ci.yml).

## Run

```bash
cargo build --locked --release -p pinch64-desktop
# Writes the Rumble Pak probe image to target/tmp/desktop-cartridge-rumble/rumble.z64.
cargo test --locked -p pinch64-desktop --test cartridge a_rumble_pak_runs_its_motor
python3 -I tools/virtual-gamepad/vpad.py verify \
    --desktop target/release/pinch64-desktop \
    --rumble-image target/tmp/desktop-cartridge-rumble/rumble.z64
```

Debug builds run the guest too slowly for the default `--hold`. The rumble
probe is the hand-assembled guest from `tests/cartridge.rs` (libdragon's
compatibility IPL3, then a controller status and a motor-start write). The
same test also writes `still.z64`, which leaves the motor off. Passing it as
`--rumble-image` is a negative control: the three vibration checks must fail.

`vpad.py serve` keeps a pad connected and prints each rumble request until
Ctrl+C. Use it for manual sessions, for example a game with `--rumble-pak` in a
window.

## Scope

This qualifies SDL's Linux evdev joystick and force-feedback path with an
xpad-style pad, on the host where it runs. It does not show that a particular
physical pad or a Windows or macOS input stack works. On Windows the
equivalent would be a virtual XInput pad through the ViGEmBus driver, for
example with the `vgamepad` package. That needs an administrator driver
install and is not part of this tool. Per-port rumble and ports 2–4 are not
exercised. Paks are port 1 only.
