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
COUNTER_SHA256 = "25547a6d77e00ab664d312ef9cc61d4b03becc05510d6f5044d4fe16f81525c6"
SRAM_BYTES = 32 * 1024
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


def source_identity(root):
    """The checkout's commit and whether tracked files differ from it, or None."""
    def git(*command):
        return subprocess.run(["git", "--no-optional-locks", "-C", str(root), *command],
                              capture_output=True, check=True, timeout=30).stdout.strip()
    try:
        revision = git("rev-parse", "--verify", "HEAD^{commit}").decode("ascii")
        dirty = bool(git("status", "--porcelain", "--untracked-files=no"))
    except (OSError, subprocess.SubprocessError, UnicodeDecodeError):
        return None
    return {"revision": revision, "dirty": dirty}


class Incomplete(Exception):
    def __init__(self, outcome, reason):
        super().__init__(reason)
        self.outcome = outcome


def require(condition, reason):
    if not condition:
        raise ControlError(reason)


def check_files(files, save):
    expected = [] if save is None else [
        {"file": "save", "path": str(save), "error": None, "conflict": None}
    ]
    require(files == expected, "unexpected persistence target, conflict or write failure")


def saved_counter(save):
    with save.open("rb") as stream:
        data = stream.read(SRAM_BYTES + 1)
    require(len(data) == SRAM_BYTES and data[4:] == b"\xff" * (SRAM_BYTES - 4),
            "wrong SRAM size or bytes outside the counter")
    return {"word": int.from_bytes(data[:4], "big"), "sha256": hashlib.sha256(data).hexdigest()}


def exercise(session, report, save):
    hello = session.hello
    report["hello"] = {key: hello[key] for key in (
        "protocol", "session", "timeline", "field", "engine", "renderer", "cartridge"
    )}
    report["last_ack"] = "hello"
    require(hello["protocol"] == 1 and hello["cartridge"] == report["rom_sha256"] and hello["engine"] == "reference"
            and hello["field"] == hello["timeline"] == 0, "unexpected starting session")
    for capability in ("controller_polls", "quit_completion"):
        if hello.get(capability) is not True:
            raise Incomplete("unsupported", f"missing {capability}")

    if save is not None:
        if hello.get("save_digests") is not True:
            raise Incomplete("unsupported", "missing save_digests")
        initial = session.call("observe", save_digests=True)
        report["last_ack"] = "observe boot"
        progress = report["progress"]
        progress["mounted_at_boot"] = initial["save_digests"]["cartridge"]
        require(initial["session"] == hello["session"] and initial["field"] == initial["timeline"] == 0
                and progress["mounted_at_boot"] == progress["expected_at_boot"],
                "wrong mounted SRAM at cold boot")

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
        state = (session.call("observe", save_digests=True) if save is not None
                 else session.call("observe"))
        report["last_ack"] = f"observe {index}"
        end = state["guest_ticks"]
        record["end_ticks"] = end
        require(state["session"] == hello["session"] and state["timeline"] == 0
                and state["field"] == step["next_field"] == index + 1 and end > start
                and state["last_polls"] == {"field": index, "ports": field["polls"]},
                "inconsistent field observation")
        if save is not None:
            for response in (field, step, state):
                check_files(response["files"], save)
            record["mounted"] = state["save_digests"]["cartridge"]
            record["committed"] = saved_counter(save)
            require(state["cartridge_save_busy"] is False
                    and record["mounted"] == record["committed"]["sha256"],
                    "guest save is busy or differs from the file")
            if index:
                require(record["committed"] == report["fields"][0]["committed"],
                        "progress changed after the first field")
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
    command = [probe, "--count-sram"] if args.cold_return else [probe]
    rom = subprocess.run(command, stdout=subprocess.PIPE, check=True,
                         timeout=args.timeout, cwd=directory).stdout
    report["rom_sha256"] = hashlib.sha256(rom).hexdigest()
    require(report["rom_sha256"] == (COUNTER_SHA256 if args.cold_return else ROM_SHA256),
            "wrong diagnostic cartridge")
    cartridge = directory / "four.z64"
    cartridge.write_bytes(rom)
    if not args.cold_return:
        launch(args, report, directory, desktop, cartridge, None)
        return

    # Both desktops own a fresh profile and control endpoint. Only the
    # read-only cartridge and the ordinary save span the two processes.
    save = directory / "counter.sav"
    report["launches"] = []
    initial = hashlib.sha256(b"\xff" * SRAM_BYTES).hexdigest()
    for index, word in enumerate((0, 2 if args.mismatch else 1)):
        profile = directory / f"boot-{index}"
        profile.mkdir()
        boot = {
            "expected": report["expected"], "rom_sha256": report["rom_sha256"],
            "fields": [], "mismatches": [], "last_ack": None, "quit_completed": False,
            "progress": {"expected_at_boot": initial, "expected_word": word},
        }
        report["launches"].append(boot)
        launch(args, boot, profile, desktop, cartridge, save)
        if index:
            require(boot["hello"]["session"] != report["launches"][0]["hello"]["session"],
                    "expected a new session")
        for mismatch in boot["mismatches"]:
            report["mismatches"].append({**mismatch, "field": f"launches[{index}]." + mismatch["field"]})
        final = saved_counter(save)
        boot["progress"]["after_quit"] = final
        require(final == boot["fields"][-1]["committed"], "save changed at shutdown")
        if final["word"] != word:
            report["mismatches"].append({
                "field": f"launches[{index}].progress.after_quit.word",
                "expected": word, "actual": final["word"],
            })
        initial = final["sha256"]


def launch(args, report, directory, desktop, cartridge, save):
    endpoint = directory / "session"
    env = {k: v for k, v in os.environ.items() if not k.startswith("SDL_")}
    env.update(DRIVERS)
    for name in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        env[name] = str(directory)
    command = [desktop, "--cartridge", "--control", endpoint, "--scale", "1",
               "--startup-json", "--no-pacing", "--engine", "reference"]
    if save is not None:
        command.extend(["--save", save])
    command.append(cartridge)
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
                    exercise(session, report, save)
                finally:
                    if (not session.pending and session.hello.get("quit_completion")
                            and child.poll() is None):
                        # Allow ordinary pad release and endpoint cleanup even on
                        # a failed comparison, a missing capability or cancel.
                        reply = session.call("quit")
                        try:
                            check_files(reply["files"], save)
                            # Older peers can acknowledge quit but lack both
                            # save digests and the busy flag. Preserve the
                            # unsupported outcome when that check stopped play.
                            if save is not None and session.hello.get("save_digests") is True:
                                progress = report["progress"]
                                progress["busy_at_quit"] = reply.get("cartridge_save_busy")
                                require(progress["busy_at_quit"] is False, "save busy or unconfirmed at quit")
                            report["quit_completed"] = True
                        finally:
                            # Reap even an unconfirmed writer under the same
                            # deadline. Acknowledgment and exit are separate.
                            child.wait()
                        require(child.returncode == 0, "desktop exit failed")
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
    parser.add_argument("--cold-return", action="store_true", help="check ordinary SRAM across two launches")
    parser.add_argument("--mismatch", action="store_true",
                        help="deliberately expect B on port 1, or a count of 2 after cold return")
    args = parser.parse_args()
    if not math.isfinite(args.timeout) or not 0 < args.timeout <= threading.TIMEOUT_MAX:
        parser.error("timeout must be positive and supported by the host")
    expected = [PRESSED.copy(), NEUTRAL]
    if args.mismatch and not args.cold_return:
        expected[0][0] = [64, 0, 0, 0]
    report = {
        "case": "sdl-four-ports", "reproduce": shlex.join(["python3", "-B", *sys.argv]),
        "source": source_identity(Path(__file__).resolve().parents[2]),
        "host": [platform.system(), platform.machine()], "timeout_seconds": args.timeout,
        "drivers": DRIVERS, "buttons": BUTTONS, "expected": expected,
        "mismatches": [], "reason": None,
    }
    if args.cold_return:
        report["case"] = "sdl-save-return"
    else:
        report.update(quit_completed=False, fields=[], last_ack=None)
    try:
        with tempfile.TemporaryDirectory(prefix="pinch64-") as directory:
            run(args, report, Path(directory).resolve())
        report["outcome"] = "fail" if report["mismatches"] else "pass"
        if report["mismatches"]:
            report["reason"] = ("guest input or progress differs" if args.cold_return
                                else "guest controller bytes differ")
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
