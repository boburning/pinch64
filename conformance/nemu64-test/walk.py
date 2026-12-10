#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Walk the pinned nemu64-test ROM through `pinch64 cartridge run`.

Each round builds the ROM with the tests that stopped Pinch64 so far listed
in NEMU64_SKIP_TESTS (see skip.patch), runs it until the ROM prints its
summary, and on a halt or a missing summary records the test that was
running as blocked. The walk ends when the summary appears. It writes
baseline.json (per-test results), output.txt (the final IS-Viewer text) and
skips.json (the stops so far).

Usage: walk.py NEMU_DIR PINCH64_BIN OUT_DIR [--fields N] [--no-render] [--resume]
NEMU_DIR is a checkout of the pinned revision with skip.patch applied and
nust64 on PATH. PINCH64_BIN is a headless build with the `rdp` feature
unless --no-render is given.
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

REPOSITORY = "https://github.com/thelemmy/nemu64-test"
REVISION = "9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c"
SUMMARY = "Finished in"
ROM = "target/mips-nintendo64-none/release/n64-systemtest.z64"


def run_rom(args, skips):
    env = dict(os.environ, NEMU64_SKIP_TESTS="\n".join(skips))
    build = subprocess.run(
        ["cargo", "run", "--release", "-q"],
        cwd=args.nemu_dir, env=env, capture_output=True, text=True,
    )
    if build.returncode != 0:
        sys.exit(f"building the ROM failed:\n{build.stderr}")
    command = [
        args.pinch64, "cartridge", "run", os.path.join(args.nemu_dir, ROM),
        "--fields", str(args.fields), "--expansion-pak", "--is-viewer",
        "--until-output", SUMMARY, "--format", "json",
    ]
    if args.render:
        command.append("--render")
    process = subprocess.run(command, capture_output=True, text=True)
    if not process.stdout.strip():
        sys.exit(f"pinch64 printed no report: {process.stderr.strip()}")
    report = json.loads(process.stdout)
    if report["is_viewer"]["dropped"]:
        sys.exit(f"the IS-Viewer dropped {report['is_viewer']['dropped']} bytes")
    return command[1:], report


def describe(report, fields):
    halt = report["halt"]
    if halt is None:
        return f"no summary within {fields} field requests"
    detail = f": {halt['detail']}" if halt["detail"] else ""
    return f"{halt['kind']}{detail} (PC {halt['pc']})"


# What follows `Test 'NAME'` in the ROM's three failure reports
# (src/tests/mod.rs): optional arguments, then the kind of failure. The
# arguments are matched greedily, so a message containing `' failed: ` would
# be split at the wrong place; no message in the pinned source does that.
FAILURE = re.compile(
    r"(?: with '(?P<input>.*)'| with unknown arguments)?"
    r" failed(?: with (?P<exception>(?:unknown )?exception))?: (?P<message>.*)"
)
# src/tests/mod.rs at REVISION prints only nonempty categories, in this
# order. Each complete statistic ends with a newline; a blank line then
# separates the optional slowest-test report from the summary.
CATEGORIES = ("Base", "Timing", "Cycle", "CP0-hazards", "Poorly-understood-quirk")
STATISTIC = re.compile(
    r"([^:]+): Failed ([0-9]+) of ([0-9]+) tests \(([0-9]+)% success rate\)\n"
)


def results(output, skips):
    """One entry per test the ROM ran or skipped, in ROM order.

    A failure report belongs to the test that is running: the ROM prints it
    after the test body and before the next test starts. Names are not
    unique, so entries are not keyed by name. A name in the skip list skips
    every test with that name.
    """
    tests, current, failed = [], None, 0
    seen = {}
    # The message of the report being read. The ROM ends each report with a
    # blank line, so lines before it continue a multi-line message.
    message = None
    for line in output.splitlines():
        started = re.fullmatch(r"(Running|Skipping) (.*)\.\.\.", line)
        if message is not None:
            if line and not started:
                message["message"] += "\n" + line
                continue
            message = None
        if started:
            name = started[2]
            seen[name] = seen.get(name, 0) + 1
            entry = {"name": name}
            if seen[name] > 1:
                entry["occurrence"] = seen[name]
            if started[1] == "Running":
                entry["status"] = "pass"
            else:
                entry.update(status="blocked", stop=skips[name])
            tests.append(entry)
            current = entry if started[1] == "Running" else None
        elif line.startswith("Test '"):
            prefix = f"Test '{current['name']}'" if current else None
            match = prefix and line.startswith(prefix) and FAILURE.fullmatch(line[len(prefix):])
            if not match:
                sys.exit(f"a failure report does not belong to the running test: {line}")
            current["status"] = "fail"
            failure = {"input": match["input"], "message": match["message"]}
            if match["exception"]:
                failure["kind"] = match["exception"]
            current.setdefault("failures", []).append(failure)
            message = failure
            failed += 1
    # A missing or partial count is not a zero-failure summary. Base can be
    # absent when only another category has executed tests.
    summary = re.search(r"^Finished in [0-9]+\.[0-9]{2}s\. ", output, re.M)
    if summary is None:
        sys.exit("the ROM's summary is missing or malformed")
    reported, previous = 0, -1
    for line in output[summary.end():].splitlines(keepends=True):
        if line == "\n":
            break
        stat = STATISTIC.fullmatch(line)
        if stat is None or stat[1] not in CATEGORIES:
            sys.exit("the ROM's summary has an incomplete or malformed statistic")
        category = CATEGORIES.index(stat[1])
        failures, total, percent = map(int, stat.group(2, 3, 4))
        if (category <= previous or total == 0 or failures > total
                or percent != (total - failures) * 100 // total):
            sys.exit("the ROM's summary has inconsistent categories or counts")
        reported += failures
        previous = category
    if previous == -1:
        sys.exit("the ROM's summary has no statistics")
    if failed != reported:
        sys.exit(f"parsed {failed} failure reports, but the ROM's summary disagrees")
    return tests


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("nemu_dir")
    parser.add_argument("pinch64")
    parser.add_argument("out_dir")
    parser.add_argument("--fields", type=int, default=6000)
    parser.add_argument("--no-render", dest="render", action="store_false")
    parser.add_argument(
        "--resume", action="store_true",
        help="start from the skips recorded in OUT_DIR/skips.json",
    )
    args = parser.parse_args()

    revision = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=args.nemu_dir,
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    if revision != REVISION:
        sys.exit(f"{args.nemu_dir} is at {revision}, not the pinned {REVISION}")

    os.makedirs(args.out_dir, exist_ok=True)
    skips_path = os.path.join(args.out_dir, "skips.json")
    skips = {}
    if args.resume:
        with open(skips_path) as file:
            skips = json.load(file)
    elif os.path.exists(skips_path):
        os.remove(skips_path)
    while True:
        command, report = run_rom(args, skips)
        output = report["is_viewer"]["output"]
        started = re.findall(r"^(Running|Skipping) (.*)\.\.\.$", output, re.M)
        print(
            f"round {len(skips) + 1}: {len(report['fields'])} requests, "
            f"{len(started)} tests started or skipped, halt {report['halt']}",
            flush=True,
        )
        if report["is_viewer"]["output_found"]:
            break
        # A stop after a skipped test, or before any test, is outside every
        # test, so charging it to an earlier test would be wrong.
        if not started or started[-1][0] != "Running":
            sys.exit("the stop cannot be attributed to a test")
        skips[started[-1][1]] = describe(report, args.fields)
        with open(skips_path, "w") as file:
            json.dump(skips, file, indent=1)

    # Keep the evidence even if parsing it stops the walk.
    with open(os.path.join(args.out_dir, "output.txt"), "w") as file:
        file.write(output)
    tests = results(output, skips)
    summary = re.search(r"^Finished in .*$", output, re.M)[0]
    patch = os.path.join(os.path.dirname(os.path.abspath(__file__)), "skip.patch")
    baseline = {
        "format": "pinch64-nemu64-baseline",
        "version": 1,
        "nemu64_test": {
            "repository": REPOSITORY,
            "revision": REVISION,
            "skip_patch_sha256": hashlib.sha256(open(patch, "rb").read()).hexdigest(),
        },
        "command": ["pinch64"] + [
            "ROM.z64" if part.endswith(".z64") else part for part in command
        ],
        "summary": summary,
        "tests": tests,
    }
    with open(os.path.join(args.out_dir, "baseline.json"), "w") as file:
        json.dump(baseline, file, indent=1)
        file.write("\n")
    counts = {}
    for test in baseline["tests"]:
        counts[test["status"]] = counts.get(test["status"], 0) + 1
    print(summary)
    print(", ".join(f"{count} {status}" for status, count in sorted(counts.items())))


if __name__ == "__main__":
    main()
