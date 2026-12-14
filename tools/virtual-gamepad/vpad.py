#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Drive pinch64-desktop with an OS-level virtual gamepad (Linux uinput).

The kernel sees an Xbox 360 pad as the xpad driver presents one, so SDL opens
it through its ordinary Linux evdev path, exactly like a physical pad. The tool
presses buttons and moves sticks, and it answers SDL's force-feedback uploads
and records every rumble request. Python 3 standard library only.

    vpad.py check
    vpad.py verify --desktop BIN --rumble-image IMAGE [--program PROGRAM] [--out DIR]
    vpad.py ports --desktop BIN --image IMAGE [--rumble-port N] [--out DIR]
    vpad.py serve

See README.md in this directory.
"""

import argparse
import errno
import fcntl
import hashlib
import json
import os
import re
import select
import signal
import struct
import subprocess
import sys
import threading
import time

# linux/input-event-codes.h
EV_SYN, EV_KEY, EV_ABS, EV_FF, EV_UINPUT = 0x00, 0x01, 0x03, 0x15, 0x0101
SYN_REPORT = 0
BTN_A, BTN_B, BTN_X, BTN_Y = 0x130, 0x131, 0x133, 0x134
BTN_TL, BTN_TR, BTN_SELECT, BTN_START = 0x136, 0x137, 0x13A, 0x13B
BTN_MODE, BTN_THUMBL, BTN_THUMBR = 0x13C, 0x13D, 0x13E
ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ = 0x00, 0x01, 0x02, 0x03, 0x04, 0x05
ABS_HAT0X, ABS_HAT0Y = 0x10, 0x11
FF_RUMBLE = 0x50
UI_FF_UPLOAD, UI_FF_ERASE = 1, 2
BUS_USB = 0x03


def _ioc(direction, nr, size):
    return direction << 30 | size << 16 | ord("U") << 8 | nr


# linux/uinput.h
UI_DEV_CREATE = _ioc(0, 1, 0)
UI_DEV_DESTROY = _ioc(0, 2, 0)
UI_SET_EVBIT = _ioc(1, 100, 4)
UI_SET_KEYBIT = _ioc(1, 101, 4)
UI_SET_ABSBIT = _ioc(1, 103, 4)
UI_SET_FFBIT = _ioc(1, 107, 4)
SYSNAME_LENGTH = 64
UI_GET_SYSNAME = _ioc(2, 44, SYSNAME_LENGTH)
# struct uinput_ff_upload: request_id, retval, then two 48-byte struct
# ff_effect (8-byte aligned on LP64 by the union's pointer member).
FF_UPLOAD = struct.Struct("=Ii48s48s")
FF_ERASE = struct.Struct("=IiI")
UI_BEGIN_FF_UPLOAD = _ioc(3, 200, FF_UPLOAD.size)
UI_END_FF_UPLOAD = _ioc(1, 201, FF_UPLOAD.size)
UI_BEGIN_FF_ERASE = _ioc(3, 202, FF_ERASE.size)
UI_END_FF_ERASE = _ioc(1, 203, FF_ERASE.size)
# struct input_event on LP64: struct timeval, type, code, value.
EVENT = struct.Struct("=qqHHi")

# The identity the xpad driver gives a wired Xbox 360 pad, so SDL maps it with
# its own controller database entry, as it would map the physical pad.
VENDOR, PRODUCT, VERSION = 0x045E, 0x028E, 0x0114
NAME = "Pinch64 virtual Xbox 360 pad"
KEYS = [BTN_A, BTN_B, BTN_X, BTN_Y, BTN_TL, BTN_TR, BTN_SELECT, BTN_START,
        BTN_MODE, BTN_THUMBL, BTN_THUMBR]
AXES = {
    ABS_X: (-32768, 32767), ABS_Y: (-32768, 32767),
    ABS_RX: (-32768, 32767), ABS_RY: (-32768, 32767),
    ABS_Z: (0, 255), ABS_RZ: (0, 255),
    ABS_HAT0X: (-1, 1), ABS_HAT0Y: (-1, 1),
}
NEUTRAL = {**{key: 0 for key in KEYS}, **{axis: 0 for axis in AXES}}


class VirtualPad:
    """A uinput Xbox 360 pad that records force-feedback requests."""

    def __init__(self, name=NAME):
        try:
            self.fd = os.open("/dev/uinput", os.O_RDWR | os.O_NONBLOCK)
        except OSError as error:
            raise SystemExit(f"cannot open /dev/uinput: {error}; see `vpad.py check`")
        fcntl.ioctl(self.fd, UI_SET_EVBIT, EV_KEY)
        fcntl.ioctl(self.fd, UI_SET_EVBIT, EV_ABS)
        fcntl.ioctl(self.fd, UI_SET_EVBIT, EV_FF)
        for key in KEYS:
            fcntl.ioctl(self.fd, UI_SET_KEYBIT, key)
        for axis in AXES:
            fcntl.ioctl(self.fd, UI_SET_ABSBIT, axis)
        fcntl.ioctl(self.fd, UI_SET_FFBIT, FF_RUMBLE)
        # The legacy struct uinput_user_dev: name, input_id, ff_effects_max,
        # absmax/absmin/absfuzz/absflat[64].
        absmax, absmin = [0] * 64, [0] * 64
        for axis, (low, high) in AXES.items():
            absmin[axis], absmax[axis] = low, high
        setup = struct.pack("=80sHHHHI64i64i64i64i", name.encode(), BUS_USB,
                            VENDOR, PRODUCT, VERSION, 16, *absmax, *absmin,
                            *[0] * 64, *[0] * 64)
        os.write(self.fd, setup)
        fcntl.ioctl(self.fd, UI_DEV_CREATE)
        self.name = name
        self.state = dict(NEUTRAL)
        self.lock = threading.Lock()
        self.log = []  # (monotonic time, kind, details)
        self.effects = {}  # id -> (strong, weak, length)
        self.playing = set()
        self.closed = False
        self.error = None  # what stopped the force-feedback thread, if anything
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def set(self, changes):
        """Release everything not in `changes`, apply them, then one SYN."""
        target = {**NEUTRAL, **changes}
        events = b""
        for code, value in target.items():
            if self.state[code] != value:
                kind = EV_KEY if code in KEYS else EV_ABS
                events += EVENT.pack(0, 0, kind, code, value)
                self.state[code] = value
        events += EVENT.pack(0, 0, EV_SYN, SYN_REPORT, 0)
        os.write(self.fd, events)

    def _record(self, kind, **details):
        with self.lock:
            self.log.append((time.monotonic(), kind, details))

    def _serve(self):
        """Answer force-feedback uploads and erasures and record plays."""
        try:
            self._serve_loop()
        except Exception as error:  # reported by `verify`; SDL's next upload would hang
            self.error = repr(error)
            print(f"virtual pad force-feedback thread failed: {error!r}", file=sys.stderr)

    def _serve_loop(self):
        while not self.closed:
            ready, _, _ = select.select([self.fd], [], [], 0.05)
            if not ready:
                continue
            try:
                data = os.read(self.fd, EVENT.size * 64)
            except OSError as error:
                if error.errno in (errno.EAGAIN, errno.EBADF):
                    continue
                raise
            for offset in range(0, len(data) - EVENT.size + 1, EVENT.size):
                _, _, kind, code, value = EVENT.unpack_from(data, offset)
                if kind == EV_UINPUT and code == UI_FF_UPLOAD:
                    self._upload(value)
                elif kind == EV_UINPUT and code == UI_FF_ERASE:
                    self._erase(value)
                elif kind == EV_FF:
                    with self.lock:
                        (self.playing.add if value else self.playing.discard)(code)
                        strong, weak, _ = self.effects.get(code, (0, 0, 0))
                    self._record("play" if value else "stop", effect=code, count=value,
                                 strong=strong, weak=weak)

    def _upload(self, request):
        buffer = bytearray(FF_UPLOAD.pack(request, 0, b"", b""))
        fcntl.ioctl(self.fd, UI_BEGIN_FF_UPLOAD, buffer)
        _, _, effect, _ = FF_UPLOAD.unpack(buffer)
        # struct ff_effect: type, id, direction, trigger (2 x u16), replay
        # (length, delay), padding, then the union; FF_RUMBLE's is
        # strong_magnitude, weak_magnitude.
        kind, ident, _, _, _, length, delay = struct.unpack_from("=HhHHHHH", effect)
        strong, weak = struct.unpack_from("=HH", effect, 16)
        ok = kind == FF_RUMBLE
        if ok:
            with self.lock:
                self.effects[ident] = (strong, weak, length)
        self._record("upload", effect=ident, type=kind, strong=strong, weak=weak,
                     length=length, delay=delay, accepted=ok)
        buffer[4:8] = struct.pack("=i", 0 if ok else -errno.EINVAL)
        fcntl.ioctl(self.fd, UI_END_FF_UPLOAD, bytes(buffer))

    def _erase(self, request):
        buffer = bytearray(FF_ERASE.pack(request, 0, 0))
        fcntl.ioctl(self.fd, UI_BEGIN_FF_ERASE, buffer)
        _, _, ident = FF_ERASE.unpack(buffer)
        with self.lock:
            self.effects.pop(ident, None)
            self.playing.discard(ident)
        self._record("erase", effect=ident)
        fcntl.ioctl(self.fd, UI_END_FF_ERASE, bytes(buffer))

    def event_node(self, timeout=10):
        """The pad's /dev/input/event* node once the kernel has published it,
        or None: the device discovery that SDL's evdev path depends on."""
        buffer = bytearray(SYSNAME_LENGTH)
        fcntl.ioctl(self.fd, UI_GET_SYSNAME, buffer)
        sysname = buffer.split(b"\0", 1)[0].decode()
        directory = f"/sys/devices/virtual/input/{sysname}"
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                events = [e for e in os.listdir(directory) if e.startswith("event")]
            except OSError:
                events = []
            if events and os.path.exists(f"/dev/input/{events[0]}"):
                return f"/dev/input/{events[0]}"
            time.sleep(0.05)
        return None

    def vibrating(self):
        """Whether an uploaded effect with a non-zero magnitude is playing."""
        with self.lock:
            return any(self.effects.get(i, (0, 0, 0))[:2] != (0, 0) for i in self.playing)

    def close(self):
        self.closed = True
        self.thread.join()
        fcntl.ioctl(self.fd, UI_DEV_DESTROY)
        os.close(self.fd)


def other_pads():
    """Existing input devices with this tool's vendor and product."""
    try:
        text = open("/proc/bus/input/devices", encoding="utf-8").read()
    except OSError:
        return []
    found = []
    for block in text.split("\n\n"):
        ident = f"Vendor={VENDOR:04x} Product={PRODUCT:04x}"
        if ident in block:
            name = re.search(r'N: Name="(.*)"', block)
            found.append(name.group(1) if name else "?")
    return found


def check():
    problems = []
    if not os.path.exists("/dev/uinput"):
        problems.append("/dev/uinput is missing: load the module with `modprobe uinput`")
    elif not os.access("/dev/uinput", os.R_OK | os.W_OK):
        problems.append("/dev/uinput is not readable and writable by this user")
    if not os.path.isdir("/sys/module/evdev"):
        problems.append("evdev is not loaded, so no /dev/input/event* node appears: `modprobe evdev`")
    if problems:
        print("\n".join(problems), file=sys.stderr)
        print("See tools/virtual-gamepad/README.md#setup.", file=sys.stderr)
        return 1
    if other_pads():
        print(f"warning: a device with the same identity exists: {other_pads()}", file=sys.stderr)
    print("ok: uinput and evdev are usable")
    return 0


# The pad states the input phase steps through, and the controller each must
# produce under crates/pinch64-desktop/README.md#gamepads: (buttons, x, y).
# A stick byte is the high byte of SDL's value with up as +Y; each value sits
# mid-bucket, so SDL's axis rescaling by up to one unit cannot move it.
def _stick(byte):
    return byte * 256 + 128


STEPS = [
    ("neutral", {}, (0x0000, 0, 0)),
    ("Xbox Y (unmapped)", {BTN_Y: 1}, (0x0000, 0, 0)),
    ("Back (unmapped)", {BTN_SELECT: 1}, (0x0000, 0, 0)),
    ("right trigger (unmapped)", {ABS_RZ: 255}, (0x0000, 0, 0)),
    ("Xbox A", {BTN_A: 1}, (0x8000, 0, 0)),
    ("Xbox X", {BTN_X: 1}, (0x4000, 0, 0)),
    ("left trigger", {ABS_Z: 255}, (0x2000, 0, 0)),
    ("left trigger under half", {ABS_Z: 100}, (0x0000, 0, 0)),
    ("Start", {BTN_START: 1}, (0x1000, 0, 0)),
    ("D-pad up", {ABS_HAT0Y: -1}, (0x0800, 0, 0)),
    ("D-pad down", {ABS_HAT0Y: 1}, (0x0400, 0, 0)),
    ("D-pad left", {ABS_HAT0X: -1}, (0x0200, 0, 0)),
    ("D-pad right", {ABS_HAT0X: 1}, (0x0100, 0, 0)),
    ("left shoulder", {BTN_TL: 1}, (0x0020, 0, 0)),
    ("right shoulder", {BTN_TR: 1}, (0x0010, 0, 0)),
    ("right stick up", {ABS_RY: -32768}, (0x0008, 0, 0)),
    ("right stick down", {ABS_RY: 32767}, (0x0004, 0, 0)),
    ("right stick left", {ABS_RX: -32768}, (0x0002, 0, 0)),
    ("right stick right", {ABS_RX: 32767}, (0x0001, 0, 0)),
    ("left stick right and up", {ABS_X: _stick(64), ABS_Y: -_stick(32)}, (0x0000, 64, 32)),
    ("left stick left and down", {ABS_X: _stick(-100), ABS_Y: -_stick(-50)}, (0x0000, -100, -50)),
    ("A + B + Z + Start", {BTN_A: 1, BTN_X: 1, ABS_Z: 255, BTN_START: 1}, (0xF000, 0, 0)),
    ("neutral", {}, (0x0000, 0, 0)),
]


def scanout_digest(buttons):
    """The trace VIDEO field for cases/m1-input-video-audio's framebuffer with
    top-left colour `buttons | 1`, from that README's region table."""
    def xrgb(pixel):
        c = [(pixel >> shift) & 0x1F for shift in (11, 6, 1)]
        r, g, b = [(v << 3) | (v >> 2) for v in c]
        return struct.pack("<I", r << 16 | g << 8 | b)
    top = xrgb(buttons | 1) * 160 + xrgb(0xF801) * 160
    bottom = xrgb(0x07C1) * 160 + xrgb(0x003F) * 160
    return "320x240:" + hashlib.sha256(top * 120 + bottom * 120).hexdigest()


class Desktop:
    """A pinch64-desktop run whose stderr is collected as it arrives."""

    def __init__(self, binary, args, out, window):
        env = dict(os.environ)
        if not window:
            env["SDL_VIDEO_DRIVER"] = "offscreen"
        env.setdefault("SDL_AUDIO_DRIVER", "dummy")
        # Only pads with this tool's identity are opened.
        env["SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT"] = f"0x{VENDOR:04x}/0x{PRODUCT:04x}"
        self.command = [binary, *args]
        self.process = subprocess.Popen(self.command, env=env, stderr=subprocess.PIPE,
                                        stdout=subprocess.DEVNULL, text=True,
                                        errors="replace")
        self.lines = []
        self.out = out
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self):
        for line in self.process.stderr:
            self.lines.append(line.rstrip("\n"))

    def wait_for(self, pattern, timeout):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if any(re.search(pattern, line) for line in self.lines):
                return True
            if self.process.poll() is not None:
                self.reader.join(1)
                return any(re.search(pattern, line) for line in self.lines)
            time.sleep(0.02)
        return False

    def finish(self, timeout=30):
        """Ask SDL to quit (SIGINT becomes SDL's quit event) and wait."""
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGINT)
        try:
            code = self.process.wait(timeout)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = self.process.wait()
        self.reader.join(5)
        return code


CONTROLLER_1 = r" is controller 1$"


def input_phase(args, pad, report):
    out = args.out
    record, trace = os.path.join(out, "input.script"), os.path.join(out, "input.trace")
    desktop = Desktop(args.desktop, ["--scale", "1", "--frames", "36000", "--record", record,
                                     "--trace", trace, args.program], out, args.window)
    phase = {"command": desktop.command, "checks": {}}
    report["input"] = phase
    named = desktop.wait_for(CONTROLLER_1, 30)
    applied = []
    if named:
        time.sleep(args.hold)
        for label, changes, expected in STEPS:
            pad.set(changes)
            applied.append(label)
            time.sleep(args.hold)
    code = desktop.finish()
    phase["exit"] = code
    phase["stderr"] = desktop.lines
    checks = phase["checks"]
    checks["controller 1 named"] = named
    checks["clean exit"] = code == 0
    if not named or not os.path.exists(record):
        return
    recorded = parse_recording(record)
    seen = collapse([state for _, state in recorded])
    wanted = collapse([expected for _, _, expected in STEPS])
    phase["recorded states"] = [list(state) for state in seen]
    phase["expected states"] = [list(state) for state in wanted]
    checks["recorded controller states match the pad"] = seen == wanted
    if seen != wanted and is_subsequence(seen, wanted):
        phase["hint"] = ("some pad states were never sampled: the build ran slower than "
                         "--hold; use a release build or a longer --hold")
    # The guest draws its top-left quadrant in buttons | 1. Each button state
    # must reach the scanout while it is held (or within two fields after).
    scanouts = parse_trace(trace)
    guest = {}
    for index, (field, state) in enumerate(recorded):
        end = recorded[index + 1][0] if index + 1 < len(recorded) else max(scanouts, default=field) + 1
        digest = scanout_digest(state[0])
        hit = any(scanouts.get(f) == digest for f in range(field, end + 2))
        guest[f"0x{state[0]:04X} from field {field}"] = hit
    phase["guest scanouts"] = guest
    checks["guest draws every recorded button state"] = bool(guest) and all(guest.values())


def parse_recording(path):
    states = []
    for line in open(path, encoding="utf-8"):
        parts = line.split("#")[0].split()
        if len(parts) == 4 and parts[0].isdigit():
            states.append((int(parts[0]), (int(parts[1], 16), int(parts[2]), int(parts[3]))))
    if not states or states[0][0] != 0:
        states.insert(0, (0, (0, 0, 0)))
    return states


def parse_trace(path):
    scanouts = {}
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            parts = line.split()
            if len(parts) == 4:
                scanouts[int(parts[0])] = parts[2]
    return scanouts


def is_subsequence(short, long):
    items = iter(long)
    return all(any(item == wanted for wanted in items) for item in short)


def collapse(states):
    return [s for i, s in enumerate(states) if i == 0 or states[i - 1] != s]


def stopped_through_sdl(log):
    """Kernel cleanup stops and erases effects too. Require an accepted
    zero upload for each played effect before its ID can be recycled."""
    played = False
    pending = set()
    for _, kind, event in log:
        effect = event["effect"]
        if kind == "erase":
            if effect in pending:
                return False
        elif kind == "play" and (event["strong"], event["weak"]) != (0, 0):
            played = True
            pending.add(effect)
        elif kind == "upload" and event["accepted"] and (event["strong"], event["weak"]) == (0, 0):
            pending.discard(effect)
    return played and not pending


def rumble_phase(args, pad, report):
    with pad.lock:
        start = len(pad.log)
    desktop = Desktop(args.desktop, ["--scale", "1", "--frames", str(args.rumble_frames),
                                     "--cartridge", "--rumble-pak", args.rumble_image],
                      args.out, args.window)
    phase = {"command": desktop.command, "checks": {}}
    report["rumble"] = phase
    named = desktop.wait_for(CONTROLLER_1, 30)
    seen_vibrating = False
    while desktop.process.poll() is None:
        seen_vibrating |= pad.vibrating()
        time.sleep(0.01)
    code = desktop.finish()
    time.sleep(0.2)  # let the closing erase or stop arrive
    with pad.lock:
        log = pad.log[start:]
    phase["exit"] = code
    phase["stderr"] = desktop.lines
    phase["force feedback"] = summarize(log)
    full = [d for _, kind, d in log if kind == "upload" and d["accepted"]
            and d["strong"] == 0xFFFF and d["weak"] == 0xFFFF]
    plays = [d for _, kind, d in log if kind == "play" and (d["strong"], d["weak"]) != (0, 0)]
    checks = phase["checks"]
    checks["controller 1 named"] = named
    checks["clean exit"] = code == 0
    checks["full-strength rumble uploaded"] = bool(full)
    checks["rumble played"] = bool(plays)
    checks["pad vibrated while the guest ran"] = seen_vibrating
    checks["pad stopped through SDL before its node closed"] = stopped_through_sdl(log)
    checks["pad still after exit"] = not pad.vibrating()
    checks["no vibration refusal"] = not any("cannot vibrate" in line for line in desktop.lines)
    checks["motor never ran without the pad"] = not any(
        "has no gamepad to vibrate" in line for line in desktop.lines)


def summarize(log):
    """The force-feedback log, with runs of identical requests counted."""
    out = []
    for when, kind, details in log:
        entry = {"kind": kind, **details}
        if out and {k: v for k, v in out[-1].items() if k not in ("repeats", "first", "last")} == entry:
            out[-1]["repeats"] += 1
            out[-1]["last"] = round(when, 3)
        else:
            out.append({**entry, "repeats": 1, "first": round(when, 3), "last": round(when, 3)})
    return out


def verify(args):
    if check():
        return 2
    os.makedirs(args.out, exist_ok=True)
    report = {"pad": {"name": NAME, "vendor": f"{VENDOR:04x}", "product": f"{PRODUCT:04x}"}}
    pad = VirtualPad()
    try:
        time.sleep(0.5)  # let udev publish the event node
        input_phase(args, pad, report)
        pad.set({})
        rumble_phase(args, pad, report)
    finally:
        pad.close()
    report["pad"]["force-feedback thread error"] = pad.error
    if pad.error and "rumble" in report:
        report["rumble"]["checks"]["force-feedback thread healthy"] = False
    passed = all(all(report[p]["checks"].values()) for p in ("input", "rumble") if p in report)
    report["passed"] = passed
    path = os.path.join(args.out, "report.json")
    with open(path, "w", encoding="utf-8") as file:
        json.dump(report, file, indent=2)
    for name in ("input", "rumble"):
        for check_name, ok in report.get(name, {}).get("checks", {}).items():
            print(f"{'pass' if ok else 'FAIL'}  {name}: {check_name}")
        if "hint" in report.get(name, {}):
            print(f"hint  {name}: {report[name]['hint']}")
    print(f"{'PASS' if passed else 'FAIL'}  report: {path}")
    return 0 if passed else 1


# Four players' pad states for the `ports` command, and what SDL and each
# N64 port must report, by the desktop README's gamepad table and the
# xpad-to-SDL layout (A south, X west, LB/RB shoulders, hat D-pad): (uinput
# changes, SDL buttons, SDL axes that must be near a value, N64 state).
PLAYERS = [
    ({BTN_A: 1, ABS_X: _stick(64), ABS_Y: -_stick(32)}, {"south"},
     {"left_x": _stick(64), "left_y": -_stick(32)}, (0x8000, 64, 32)),
    ({BTN_X: 1, ABS_Z: 255}, {"west"}, {"left_trigger": 32767}, (0x6000, 0, 0)),
    ({ABS_HAT0Y: -1, ABS_RX: 32767}, {"dpad_up"}, {"right_x": 32767}, (0x0801, 0, 0)),
    ({BTN_START: 1, BTN_TR: 1, ABS_X: _stick(-100)}, {"start", "right_shoulder"},
     {"left_x": _stick(-100)}, (0x1010, -100, 0)),
]


def _matches(reading, buttons, axes):
    if reading is None or set(reading["buttons"]) != buttons:
        return False
    for name in ("left_x", "left_y", "right_x", "right_y", "left_trigger", "right_trigger"):
        if abs(reading[name] - axes.get(name, 0)) > 1:
            return False
    return True


def _control():
    """The desktop's control client, from tools/desktop-control. Appended to
    the module path, so it cannot shadow the standard library, and without
    writing bytecode into the tree."""
    here = os.path.dirname(os.path.abspath(__file__))
    sys.path.append(os.path.join(here, "..", "desktop-control"))
    sys.dont_write_bytecode = True
    import pinch64_control
    return pinch64_control


def _nonzero_plays(pad):
    with pad.lock:
        return [d for _, kind, d in pad.log
                if kind == "play" and (d["strong"], d["weak"]) != (0, 0)]


def _remove_stale(desktop, control_file):
    """A crashed desktop leaves its control file; it names no live session."""
    if os.path.exists(control_file) and desktop.process.poll() is not None:
        os.remove(control_file)


def ports(args):
    """Four OS-level pads on ports 1-4 of a `--control` session: routing,
    sampling, hotplug and Rumble Pak routing, synchronized through the
    session's own observations instead of sleeps."""
    if check():
        return 2
    others = other_pads()
    if others:
        print(f"other devices with this identity are connected: {others}; the "
              "desktop would open them too, so four pads cannot have ports 1-4. "
              "Disconnect them, and run one `ports` at a time.", file=sys.stderr)
        return 2
    control = _control()
    os.makedirs(args.out, exist_ok=True)
    tag = f"{os.getpid()}"
    port_number = args.rumble_port
    motor = port_number - 1
    pak = ["--rumble-pak"] if motor == 0 else ["--port-rumble-pak", str(port_number)]
    report = {"checks": {}, "pads": {}, "ports": {}, "rumble_port": port_number}
    checks = report["checks"]
    every, pads, desktop, session = [], [], None, None
    control_file = os.path.join(args.out, f"ports-{tag}.control")
    if os.path.exists(control_file):
        # Left by an earlier run with this process id; no live session owns it.
        os.remove(control_file)
    interrupted = None

    def new_pad(name):
        pad = VirtualPad(f"{NAME} {tag}-{name}")
        every.append(pad)
        # Confirm the device node exists before any input is sent.
        node = pad.event_node()
        report["pads"][pad.name] = node
        if node is None:
            checks[f"pad {name} published as an event node"] = False
            raise RuntimeError(f"pad {name} has no event node")
        return pad, node

    def deadline_loop(what):
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            yield
            time.sleep(0.02)
        checks[what] = False
        raise RuntimeError(f"timed out: {what}")

    try:
        for index in range(4):
            pads.append(new_pad(str(index + 1))[0])
        checks["four pads published as event nodes"] = True
        desktop = Desktop(args.desktop, ["--scale", "1", "--cartridge", *pak,
                                         "--control", control_file,
                                         "--record", os.path.join(args.out, "ports.script"),
                                         args.image], args.out, args.window)
        for _ in deadline_loop("the desktop wrote its control file"):
            if desktop.process.poll() is not None:
                checks["the desktop wrote its control file"] = False
                raise RuntimeError(f"the desktop exited with {desktop.process.returncode}")
            if os.path.exists(control_file):
                break
        session = control.Session(control_file, timeout=args.timeout)

        def observe_until(condition, what):
            for _ in deadline_loop(what):
                observed = session.call("observe")
                if condition(observed):
                    return observed

        nodes = [report["pads"][pad.name] for pad in pads]
        observed = observe_until(
            lambda o: sorted(p["path"] or "" for p in o["ports"]) == sorted(nodes),
            "SDL opened the four pads, each on its own port")
        checks["SDL opened the four pads, each on its own port"] = True
        port_of = {p["path"]: p["port"] - 1 for p in observed["ports"]}
        order = [port_of[node] for node in nodes]
        report["ports"] = {pad.name: port + 1 for pad, port in zip(pads, order)}
        for pad in pads:
            # A press SDL reads on exactly one port proves which pad that is.
            pad.set({BTN_B: 1})
            port = port_of[report["pads"][pad.name]]
            observe_until(lambda o, port=port: [
                "east" in (p["sdl"] or {}).get("buttons", []) for p in o["ports"]
            ] == [i == port for i in range(4)], f"{pad.name} reads only on its port")
            pad.set({})
        checks["each pad reads only on its port"] = True

        # Each round, every pad takes a different player's state.
        rounds = []
        for shift in range(4):
            wanted = [PLAYERS[(port + shift) % 4] for port in range(4)]
            for pad in pads:
                pad.set(wanted[port_of[report["pads"][pad.name]]][0])
            observe_until(lambda o, wanted=wanted: all(
                _matches(o["ports"][i]["sdl"], wanted[i][1], wanted[i][2]) for i in range(4)),
                f"round {shift + 1}: SDL read every pad's state")
            step = session.step(1)
            got = [step["fields"][0]["ports"][i] for i in range(4)]
            expected = [{"buttons": f"0x{w[3][0]:04x}", "x": w[3][1], "y": w[3][2]} for w in wanted]
            rounds.append({"field": step["fields"][0]["field"], "ports": got,
                           "expected": expected})
        report["rounds"] = rounds
        checks["every port received its own player's state in every round"] = all(
            r["ports"] == r["expected"] for r in rounds)

        # SDL decides device order. Follow the paths observed at discovery.
        target = pads[order.index(motor)]
        session.step(30)

        def target_on(observation):
            # Keep the last reply even when the wrong controller was asked.
            report["rumble"] = [p["rumble"] for p in observation["ports"]]
            return (report["rumble"][motor] or {}).get("on")

        observe_until(target_on, f"the adapter asked port {port_number}'s pad to vibrate")
        checks["only the selected port requested rumble"] = all(
            r is not None and r["on"] == (i == motor) and not r["refused"]
            for i, r in enumerate(report["rumble"]))
        vibrating = f"the Rumble Pak vibrates the pad on port {port_number}"
        for _ in deadline_loop(vibrating):
            if _nonzero_plays(target):
                break
        checks[vibrating] = True

        # Keep the vibrating pad connected through exit. Use a non-keyboard
        # port so the disconnected state is visible to the guest.
        swap = 2 if motor == 1 else 1
        index = order.index(swap)
        removed = pads[index]
        removed.set({BTN_A: 1})
        observe_until(lambda o: "south" in (o["ports"][swap]["sdl"] or {}).get("buttons", []),
                      f"port {swap + 1} reads the held button")
        removed.close()
        observe_until(lambda o: o["ports"][swap]["path"] is None, "SDL removed the unplugged pad")
        step = session.step(1)
        checks["an unplugged port is empty"] = step["fields"][0]["ports"][swap] is None
        replacement, node = new_pad("5")
        pads[index] = replacement
        observe_until(lambda o: o["ports"][swap]["path"] == node, f"the new pad took port {swap + 1}")
        report["ports"][removed.name] = None
        report["ports"][replacement.name] = swap + 1
        step = session.step(1)
        checks["a new pad is connected and neutral"] = (
            step["fields"][0]["ports"][swap] == {"buttons": "0x0000", "x": 0, "y": 0})
        session.call("quit")
        session.close()
        session = None
        code = desktop.process.wait(args.timeout)
        checks["clean exit"] = code == 0
    except BaseException as error:  # the report is written, then an interrupt re-raised
        report["error"] = f"{type(error).__name__}: {error}"
        checks.setdefault("completed", False)
        if not isinstance(error, Exception):
            interrupted = error
    finally:
        cleanup = []
        if session is not None:
            cleanup.append(session.close)
        if desktop is not None:
            cleanup.append(desktop.finish)
            cleanup.append(lambda: _remove_stale(desktop, control_file))
        cleanup += [pad.close for pad in every if not pad.closed]
        for step_ in cleanup:
            try:
                step_()
            except Exception as error:
                report.setdefault("cleanup errors", []).append(repr(error))
                checks["session and device cleanup"] = False
        if desktop is not None:
            report["stderr"] = desktop.lines
        errors = {pad.name: pad.error for pad in every if pad.error}
        if errors:
            report["force-feedback thread errors"] = errors
            checks["force-feedback threads healthy"] = False
        # A timeout can itself be evidence of a routing error. Include
        # every pad's events, including cleanup, even on that path.
        feedback = {}
        for pad in every:
            with pad.lock:
                feedback[pad.name] = list(pad.log)
        report["force feedback"] = {name: summarize(log) for name, log in feedback.items()}
    if "error" not in report:
        checks[f"port {port_number}'s pad was stopped through SDL"] = stopped_through_sdl(
            feedback[target.name])
        checks["no other pad was asked to vibrate"] = not any(
            log for name, log in feedback.items() if name != target.name)
    passed = bool(checks) and all(checks.values())
    report["passed"] = passed
    path = os.path.join(args.out, "ports-report.json")
    with open(path, "w", encoding="utf-8") as file:
        json.dump(report, file, indent=2)
    for name, ok in checks.items():
        print(f"{'pass' if ok else 'FAIL'}  ports: {name}")
    if "error" in report:
        print(f"error  {report['error']}")
    print(f"{'PASS' if passed else 'FAIL'}  report: {path}")
    if interrupted is not None:
        raise interrupted
    return 0 if passed else 1


def serve(_args):
    """Keep a pad connected and print force-feedback requests until Ctrl+C."""
    if check():
        return 2
    pad = VirtualPad()
    print(f"{NAME} connected; Ctrl+C removes it", flush=True)
    shown = 0
    try:
        while True:
            time.sleep(0.1)
            with pad.lock:
                new, shown = pad.log[shown:], len(pad.log)
            for when, kind, details in new:
                print(f"{when:.3f} {kind} {details}", flush=True)
    except KeyboardInterrupt:
        pass
    finally:
        pad.close()
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("check", help="check that uinput and evdev are usable")
    run = sub.add_parser("verify", help="drive pinch64-desktop and check input and rumble")
    run.add_argument("--desktop", required=True, help="the pinch64-desktop binary")
    run.add_argument("--program", default="cases/m1-input-video-audio/program.bin",
                     help="the M1 input diagnostic program")
    run.add_argument("--rumble-image", required=True,
                     help="a cartridge image whose guest runs a Rumble Pak motor")
    run.add_argument("--out", default="target/virtual-gamepad", help="output directory")
    run.add_argument("--hold", type=float, default=0.5, help="seconds per pad state")
    run.add_argument("--rumble-frames", type=int, default=120, help="fields in the rumble run")
    run.add_argument("--window", action="store_true", help="show the window instead of offscreen video")
    four = sub.add_parser("ports", help="drive four pads into a --control session")
    four.add_argument("--desktop", required=True, help="the pinch64-desktop binary")
    four.add_argument("--image", required=True,
                      help="a cartridge image whose guest runs a Rumble Pak motor")
    four.add_argument("--rumble-port", type=int, choices=range(1, 5), default=1,
                      help="controller whose motor the image runs (default: 1)")
    four.add_argument("--out", default="target/virtual-gamepad", help="output directory")
    four.add_argument("--timeout", type=float, default=30, help="seconds to wait for any condition")
    four.add_argument("--window", action="store_true", help="show the window instead of offscreen video")
    sub.add_parser("serve", help="keep a pad connected and print rumble requests")
    args = parser.parse_args()
    return {"check": lambda _: check(), "verify": verify, "ports": ports,
            "serve": serve}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())
