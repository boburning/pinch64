#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Walk the pinned nemu64-test ROM through `pinch64 cartridge run`.

Each round builds the ROM with the tests that stopped Pinch64 so far listed
in NEMU64_SKIP_TESTS (see skip.patch), runs it until the ROM prints its
summary, and on a halt or a missing summary records the test that was
running as blocked. The walk ends when the summary appears. It writes
baseline.json (per-test results) and output.txt (the final IS-Viewer text).

Usage: walk.py NEMU_DIR PINCH64_BIN OUT_DIR [--fields N] [--no-render]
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
    subprocess.run(
        ["cargo", "run", "--release", "-q"],
        cwd=args.nemu_dir, env=env, check=True, capture_output=True,
    )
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
    return command[1:], json.loads(process.stdout)


def describe(report, fields):
    halt = report["halt"]
    if halt is None:
        return f"no summary within {fields} field requests"
    detail = f": {halt['detail']}" if halt["detail"] else ""
    return f"{halt['kind']}{detail} (PC {halt['pc']})"


def results(output, skips):
    """Per-test status in ROM order, with failure messages."""
    tests, failures = {}, {}
    for line in output.splitlines():
        if match := re.fullmatch(r"Running (.*)\.\.\.", line):
            tests.setdefault(match[1], {"status": "pass"})
        elif match := re.fullmatch(r"Skipping (.*)\.\.\.", line):
            tests[match[1]] = {"status": "blocked", "stop": skips[match[1]]}
        elif match := re.match(r"Test '(.*?)'( with '(.*?)')? failed: (.*)", line):
            tests.setdefault(match[1], {"status": "pass"})
            tests[match[1]]["status"] = "fail"
            failures.setdefault(match[1], []).append(
                {"input": match[3], "message": match[4]}
            )
    listed = []
    for name, entry in tests.items():
        if name in failures:
            entry["failures"] = failures[name]
        listed.append({"name": name, **entry})
    return listed


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("nemu_dir")
    parser.add_argument("pinch64")
    parser.add_argument("out_dir")
    parser.add_argument("--fields", type=int, default=6000)
    parser.add_argument("--no-render", dest="render", action="store_false")
    args = parser.parse_args()

    revision = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=args.nemu_dir,
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    if revision != REVISION:
        sys.exit(f"{args.nemu_dir} is at {revision}, not the pinned {REVISION}")

    skips = {}
    while True:
        command, report = run_rom(args, skips)
        output = report["is_viewer"]["output"]
        running = re.findall(r"^Running (.*)\.\.\.$", output, re.M)
        print(
            f"round {len(skips) + 1}: {len(report['fields'])} requests, "
            f"{len(running)} tests run, halt {report['halt']}",
            flush=True,
        )
        if report["is_viewer"]["output_found"]:
            break
        if not running or running[-1] in skips:
            sys.exit("the stop cannot be attributed to a test")
        skips[running[-1]] = describe(report, args.fields)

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
        "tests": results(output, skips),
    }
    os.makedirs(args.out_dir, exist_ok=True)
    with open(os.path.join(args.out_dir, "baseline.json"), "w") as file:
        json.dump(baseline, file, indent=1)
        file.write("\n")
    with open(os.path.join(args.out_dir, "output.txt"), "w") as file:
        file.write(output)
    counts = {}
    for test in baseline["tests"]:
        counts[test["status"]] = counts.get(test["status"], 0) + 1
    print(summary)
    print(", ".join(f"{count} {status}" for status, count in sorted(counts.items())))


if __name__ == "__main__":
    main()
