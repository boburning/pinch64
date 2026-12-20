#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check two scripted headless boots with only the first ordinary save carried over.

Use a canonical z64 image and independent expectations for each complete save.
The one-based resume request names a known non-neutral controller 1 reply.
An unchanged second save also needs an expected final rendered frame.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

bench = runpy.run_path(str(Path(__file__).with_name("bench.py")))


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def check(report, output, *, cartridge, expansion, render, fields, expected, previous=None):
    completed, count, ticks, halted = bench["observed_progress"](report, fields)
    require(count == fields and completed and not halted and report["halt"] is None,
            "incomplete field run")
    require(report["cartridge_sha256"] == cartridge and report["expansion_pak"] is expansion,
            "unexpected cartridge or launch hardware")
    require((isinstance(report["renderer"], str) and report["renderer"]) if render
            else report["renderer"] is None, "unexpected renderer selection")
    if render:
        require(any(field["scanout"] for field in report["fields"]), "no rendered field")
    board = report["save"]
    require(report["save_written"] is True and board and board["busy"] is False,
            "no completed cartridge save")
    size = board["bytes"]
    require(type(size) is int and 0 < size <= 128 * 1024 and output.stat().st_size == size
            and board["kind"] in ("eeprom", "sram", "flashram"),
            "invalid cartridge save size")
    blank = digest(b"\xff" * size)
    initial = blank if previous is None else previous
    require(board["initial_sha256"] == initial, "incorrect save mounted at boot")
    require(board["changed"] is (initial != expected) and expected != blank
            and board["final_sha256"] == digest(output.read_bytes()) == expected,
            "committed progress differs from expectation")
    return {"requests": count, "completed_fields": completed, "ticks": ticks,
            "save_kind": board["kind"], "save_bytes": size}


def check_return(report, request, reply, frame):
    record = report["fields"][request - 1]
    poll = record["polls"][0]
    require(isinstance(poll, dict) and poll["bytes"] == list(reply)
            and all(type(b) is int for b in poll["bytes"]),
            "expected controller reply missing after restart")
    if "count" in poll:
        require(type(poll["count"]) is int and poll["count"] > 0, "invalid controller poll count")
    start = report["fields"][request - 2]["ticks"] if request > 1 else 0
    require(type(poll["guest_ticks"]) is int and start <= poll["guest_ticks"] <= record["ticks"],
            "controller reply outside the requested interval")
    if frame:
        final = report["fields"][-1]["scanout"]
        require(final and final["rgb_sha256"] == frame, "unexpected final resumed frame")


def run(args, folder):
    command = [args.build.absolute(), "cartridge", "run", "--format", "json", "--controller-polls"]
    if args.expansion_pak:
        command.append("--expansion-pak")
    if args.render:
        command.append("--render")
    if args.native:
        command.extend(("--engine", "native", "--require-native-retirement"))
    build = bench["executable_sha256"](args.build)
    cartridge = bench["executable_sha256"](args.rom)
    result = {"executable_sha256": build}
    fill_reports = {}
    first = folder / "earned.sav"
    for phase, (script, fields, expected) in (("earn", args.earn), ("resume", args.resume)):
        output = first if phase == "earn" else folder / "resumed.sav"
        options = ["--fields", fields, "--input", Path(script).absolute(), "--save-out", output]
        if phase == "resume":
            options.extend(("--save", first))
        try:
            child = subprocess.run([*command, *options, args.rom.absolute()], cwd=folder,
                                   capture_output=True, timeout=args.timeout, check=True)
            report = bench["read_report"](child.stdout)
            if args.native:
                cpu = bench["execution_evidence"](report, "native", None)["stats"]
                require(cpu and cpu["native_retired"], "no generated CPU work")
                bench["check_fill_schema"](fill_reports, build, cpu)
            result[phase] = check(report, output, cartridge=cartridge, expansion=args.expansion_pak,
                                  render=args.render, fields=int(fields), expected=expected,
                                  previous=args.earn[2] if phase == "resume" else None)
            if phase == "resume":
                require(report["renderer"] == result.get("renderer"), "renderer changed on reopen")
                require(report["save"]["kind"] == result["earn"]["save_kind"]
                        and report["save"]["bytes"] == result["earn"]["save_bytes"]
                        and digest(first.read_bytes()) == args.earn[2], "save or board changed on disk")
                check_return(report, args.request, args.reply, args.resume_rgb)
            elif args.render:
                result["renderer"] = report["renderer"]
        except subprocess.TimeoutExpired:
            sys.exit(f"{phase}: timed out")
        except subprocess.CalledProcessError as error:
            sys.exit(f"{phase}: cartridge run failed (exit {error.returncode})")
        except (KeyError, TypeError, IndexError, OSError, OverflowError, json.JSONDecodeError):
            sys.exit(f"{phase}: invalid report or missing output")
        except ValueError as error:
            sys.exit(f"{phase}: {error}")
    require(bench["executable_sha256"](args.build) == build, "executable changed during replay")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("build", type=Path)
    parser.add_argument("rom", type=Path)
    for name in ("--earn", "--resume"):
        parser.add_argument(name, required=True, nargs=3, metavar=("INPUT", "REQUESTS", "SAVE_SHA256"))
    parser.add_argument("--poll", nargs=2, required=True, metavar=("REQUEST", "P1_HEX"))
    parser.add_argument("--resume-rgb", help="expected resumed final scanout SHA-256 with --render")
    parser.add_argument("--render", action="store_true")
    parser.add_argument("--native", action="store_true")
    parser.add_argument("--expansion-pak", action="store_true")
    parser.add_argument("--timeout", type=float, required=True, help="seconds per process")
    args = parser.parse_args()
    try:
        for _, count, expected in (args.earn, args.resume):
            require(0 < int(count) <= 2**32 - 1 and re.fullmatch("[0-9a-f]{64}", expected),
                    "expected positive request count and lowercase save SHA-256")
        args.request = int(args.poll[0])
        args.reply = bytes.fromhex(args.poll[1])
        require(0 < args.request <= int(args.resume[1]) and len(args.reply) == 4 and any(args.reply),
                "expected a resumed request and four non-neutral Joybus bytes")
        require(math.isfinite(args.timeout) and args.timeout > 0, "invalid timeout")
        if args.resume_rgb is not None:
            require(args.render and re.fullmatch("[0-9a-f]{64}", args.resume_rgb),
                    "expected --render and lowercase RGB SHA-256")
        require(args.earn[2] != args.resume[2] or args.resume_rgb,
                "unchanged progress needs a rendered continuation objective")
    except ValueError as error:
        parser.error(str(error))
    with tempfile.TemporaryDirectory() as tmp:
        try:
            print(json.dumps(run(args, Path(tmp)), indent=2))
        except ValueError as error:
            sys.exit(str(error))


if __name__ == "__main__":
    main()
