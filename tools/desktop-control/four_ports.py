#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the public four-port cartridge against a fresh SDL desktop process."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shlex
import subprocess
import sys
import tempfile
import threading
import time

from pinch64_control import ControlError, Session

ROM_SHA256 = "900ac13d72ffd76b6e9e4edf7c60a08df9e7bf778c01ecb7abb978782ff760ce"
BUTTONS = ("south", "start", "west", "dpad_up")
# Joybus A, Start, B, D-up in the high byte. No other buttons or stick motion.
PRESSED = [[button, 0, 0, 0] for button in (128, 16, 64, 8)]
NEUTRAL = [[0, 0, 0, 0] for _ in BUTTONS]
DRIVERS = {
    "SDL_VIDEO_DRIVER": "offscreen",
    "SDL_AUDIO_DRIVER": "dummy",
    "SDL_RENDER_DRIVER": "software",
    "SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT": "0x0000/0x0000",
}


class Incomplete(Exception):
    def __init__(self, outcome, reason):
        super().__init__(reason)
        self.outcome = outcome


def require(condition, reason):
    if not condition:
        raise ControlError(reason)


def exercise(session, report):
    hello = session.hello
    report["hello"] = {key: hello[key] for key in (
        "protocol", "session", "timeline", "field", "engine", "renderer", "cartridge"
    )}
    report["last_ack"] = "hello"
    require(hello["protocol"] == 1 and hello["cartridge"] == ROM_SHA256 and hello["engine"] == "reference"
            and hello["field"] == hello["timeline"] == 0, "unexpected starting session")
    for capability in ("controller_polls", "quit_completion"):
        if hello.get(capability) is not True:
            raise Incomplete("unsupported", f"missing {capability}")

    for port in range(1, 5):
        require(session.attach(f"p{port}", port) == port, f"wrong port for p{port}")
        report["last_ack"] = f"attach p{port}"

    start = 0
    for index, expected in enumerate(report["expected"]):
        pads = {f"p{i}": {"buttons": [button] if index == 0 else []}
                for i, button in enumerate(BUTTONS, 1)}
        session.set(**pads)
        report["last_ack"] = f"set {index}"
        step = session.step()
        report["last_ack"] = f"step {index}"
        field, = step["fields"]
        record = {key: field[key] for key in (
            "field", "timeline", "outcome", "halt", "pads", "ports", "polls"
        )}
        report["fields"].append(record)
        if field["outcome"] == "no_field":
            raise Incomplete("timed_out", "guest field budget exhausted")
        require(field["halt"] is None and field["outcome"] == "field"
                and step["stop"] == "fields" and step["ran"] == 1
                and field["field"] == index and field["timeline"] == 0,
                "guest did not complete the requested field")
        state = session.call("observe")
        report["last_ack"] = f"observe {index}"
        end = state["guest_ticks"]
        record["end_ticks"] = end
        require(state["session"] == hello["session"] and state["timeline"] == 0
                and state["field"] == step["next_field"] == index + 1 and end > start
                and state["last_polls"] == {"field": index, "ports": field["polls"]},
                "inconsistent field observation")
        require(len(field["polls"]) == 4, "missing port observations")
        for port, (poll, wanted) in enumerate(zip(field["polls"], expected), 1):
            pad = field["pads"][f"p{port}"]
            require(pad["port"] == port and pad["sdl"]["buttons"] == pads[f"p{port}"]["buttons"],
                    f"SDL did not apply p{port} input")
            if poll is not None:
                require(start <= poll["guest_ticks"] < end, "poll outside field")
            actual = poll["bytes"] if poll is not None else None
            if wanted != actual:
                report["mismatches"].append({
                    "field": f"fields[{index}].polls[{port - 1}].bytes",
                    "expected": wanted, "actual": actual,
                })
        start = end


def run(args, report, directory):
    suffix = ".exe" if os.name == "nt" else ""
    desktop = (args.bin_dir / ("pinch64-desktop" + suffix)).resolve()
    probe = (args.bin_dir / "examples" / ("four-port-probe" + suffix)).resolve()
    with desktop.open("rb") as binary:
        report["desktop_sha256"] = hashlib.file_digest(binary, "sha256").hexdigest()
    rom = subprocess.run([probe], stdout=subprocess.PIPE, check=True,
                         timeout=args.timeout, cwd=directory).stdout
    report["rom_sha256"] = hashlib.sha256(rom).hexdigest()
    require(report["rom_sha256"] == ROM_SHA256, "wrong diagnostic cartridge")
    cartridge = directory / "four.z64"
    cartridge.write_bytes(rom)
    endpoint = directory / "session"
    env = {k: v for k, v in os.environ.items() if not k.startswith("SDL_")}
    env.update(DRIVERS)
    for name in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        env[name] = str(directory)
    command = [desktop, "--cartridge", "--control", endpoint, "--scale", "1",
               "--startup-json", "--no-pacing", "--engine", "reference", cartridge]
    deadline = time.monotonic() + args.timeout
    with subprocess.Popen(command, env=env, cwd=directory, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        # A socket inactivity timeout alone cannot bound a trickling peer.
        expired = threading.Event()

        def stop():
            expired.set()
            child.kill()

        timer = threading.Timer(args.timeout, stop)
        try:
            timer.start()
            # The endpoint is reserved before video initialization. Wait for
            # the event loop under the same process deadline as the session.
            line = child.stdout.readline(1024)
            require(line.endswith(b"\n"), "missing or incomplete desktop startup report")
            startup = json.loads(line)
            require(startup["format"] == "pinch64-desktop-startup" and startup["version"] == 1
                    and startup["requests_attempted"] == 0, "unexpected desktop startup report")
            report["startup"] = startup
            if startup["outcome"] == "error":
                # Preserve the normal startup exit status under the host timer.
                child.wait()
                raise ControlError("desktop initialization failed")
            require(startup["outcome"] == "ready" and startup["stage"] == "control",
                    "desktop did not reach control readiness")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("control startup deadline expired")
            with Session(endpoint, timeout=remaining) as session:
                try:
                    exercise(session, report)
                finally:
                    if (not session.pending and session.hello.get("quit_completion")
                            and child.poll() is None):
                        # Allow ordinary pad release and endpoint cleanup even on
                        # a failed comparison, a missing capability or cancel.
                        require(session.call("quit")["files"] == [], "unexpected persistence")
                        report["quit_completed"] = True
                        require(child.wait() == 0, "desktop exit failed")
                        require(not endpoint.exists(), "control endpoint left behind")
            require(report["quit_completed"], "quit did not complete")
        finally:
            timer.cancel()
            if timer.ident is not None:
                timer.join()
            if child.poll() is None:
                child.kill()
            report["exit"] = child.wait()
            if expired.is_set():
                raise Incomplete("timed_out", "desktop host deadline expired")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin-dir", type=Path, default=Path("target/release"))
    parser.add_argument("--timeout", type=float, default=60, help="seconds per process")
    parser.add_argument("--mismatch", action="store_true", help="deliberately expect B on port 1")
    args = parser.parse_args()
    if not math.isfinite(args.timeout) or not 0 < args.timeout <= threading.TIMEOUT_MAX:
        parser.error("timeout must be positive and supported by the host")
    expected = [PRESSED.copy(), NEUTRAL]
    if args.mismatch:
        expected[0][0] = [64, 0, 0, 0]
    report = {
        "case": "sdl-four-ports", "reproduce": shlex.join(["python3", "-B", *sys.argv]),
        "host": [platform.system(), platform.machine()], "timeout_seconds": args.timeout,
        "drivers": DRIVERS, "buttons": BUTTONS, "expected": expected,
        "quit_completed": False, "fields": [], "mismatches": [], "last_ack": None, "reason": None,
    }
    try:
        with tempfile.TemporaryDirectory(prefix="pinch64-") as directory:
            run(args, report, Path(directory).resolve())
        report["outcome"] = "fail" if report["mismatches"] else "pass"
        if report["mismatches"]:
            report["reason"] = "guest controller bytes differ"
    except KeyboardInterrupt:
        report.update(outcome="error", reason="cancelled")
    except Incomplete as error:
        report.update(outcome=error.outcome, reason=str(error))
    except (TimeoutError, subprocess.TimeoutExpired) as error:
        report.update(outcome="timed_out", reason=str(error))
    except (OSError, ControlError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        report.update(outcome="error", reason=str(error)[:512])
    print(json.dumps(report))
    return int(report["outcome"] != "pass")


if __name__ == "__main__":
    sys.exit(main())
