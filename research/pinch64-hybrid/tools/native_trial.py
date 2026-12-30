#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Try a cartridge's mapped functions against the interpreter on Fast v1.

Use the Linux x86-64 research binary. IMAGE supplies the symbol map's
bytes and ROM is the cartridge to boot. Each process builds fresh code.
Keep the new work directory and the trial's JSON private.

Exit 0 for all nine conditions, 1 for a failed verdict and 2 for usage
or a trial that could not run. Host speed is separate from the verdict.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
THRESHOLD = 95
PARTS = ("compiled", "stepped_inside", "stepped_outside", "interpreted")
# Both instruction and data fills use line_fill_ticks. One tick is four
# CPU quarter ticks. No command-line or inherited timing overrides.
CONTRACT = {
    "drawing_percent": 100,
    "timing": {"name": "fast", "version": 2, "costs": {
        "burst_instruction_ticks": 1, "line_fill_ticks": 44,
        "rsp_half_ticks": 3, "slice_ticks": 3072}},
}


def same(a, b):
    """Compare the entire JSON value without equating true with 1."""
    return (json.dumps(a, sort_keys=True, allow_nan=False)
            == json.dumps(b, sort_keys=True, allow_nan=False))


def count(value):
    if type(value) is not int or not 0 <= value < 2**64:
        raise ValueError("expected an unsigned counter")
    return value


def position(run):
    return run["report"]["fields"][-1]["at"]


def check_live(run, fields):
    report = run["report"]
    if not same({k: report[k] for k in CONTRACT}, CONTRACT):
        raise ValueError("unexpected timing contract")
    if not isinstance(report["fields"], list) or len(report["fields"]) != fields:
        raise ValueError("unexpected number of field requests")
    for stop in report["fields"]:
        count(stop["at"]["retired"])
        count(stop["at"]["faults"])
    registers = report["cpu"]["gpr"]
    if (not re.fullmatch("[a-f0-9]{64}", report["rom_sha256"])
            or not isinstance(registers, list) or len(registers) != 32):
        raise ValueError("incomplete cartridge report")
    for key in ("compiled", "interpreted"):
        count(report["rsp"][key])


def read_receipt(path):
    identity = read_object(path)
    if not same(identity.get("contract"), CONTRACT):
        raise ValueError("unexpected bus recording timing")
    digest = identity["sha256"]
    if (not isinstance(digest, list) or len(digest) != 32
            or any(count(byte) > 255 for byte in digest)):
        raise ValueError("invalid recording identity")
    return identity


def parts_add_up(run):
    share = run["share"]
    retired = count(position(run)["retired"])
    return (sum(count(share[k]) for k in PARTS) == retired > 0
            and count(share["by_word"]) <= share["compiled"])


def equal_state(a, b):
    digest = a.get("state_digest")
    return (isinstance(digest, str) and re.fullmatch("[a-f0-9]{64}", digest) is not None
            and digest == b.get("state_digest"))


def verdict(interpreted, compiled, identity, replayed, fields):
    plain_status, plain = interpreted
    built_status, built = compiled
    replay_status, replay = replayed
    at = position(built)
    retired = at["retired"]
    share = built["share"]
    # A failed replay can stop before reporting any counts. Never infer a
    # successful checkpoint or any compiled work from diagnostic text.
    matched = False
    if replay:
        executed = sum(count(replay[k]) for k in ("compiled", "interpreted", "stepped"))
        matched = (replay_status == 0 and executed == retired
                   and count(replay["faults"]) == at["faults"]
                   and count(identity["checkpoints"]) == count(replay["checkpoints"]) == fields > 0)
    partitioned = (parts_add_up(plain) and parts_add_up(built)
                   and plain["share"]["compiled"] == 0)
    return {
        "runs_succeeded": plain_status == built_status == 0,
        "final_state_equal": equal_state(plain["report"], built["report"]),
        "report_equal": same(plain["report"], built["report"]),
        "same_instructions": same(identity["at"], at) and same(position(plain), at),
        "every_checkpoint_matches": matched,
        "replay_ran_compiled": bool(replay) and replay["compiled"] > replay["interpreted"],
        "one_start": count(identity["starts"]) == 1,
        "parts_add_up": partitioned,
        "share_reached": 100 * share["compiled"] >= THRESHOLD * retired > 0,
    }


def thread_ns(run):
    value = run.get("thread_cpu_ns")
    return value if type(value) is int and 0 < value < 2**128 else None


def comparison(control, interpreted, compiled):
    status, run = control
    plain_status, logged = interpreted
    built_status, built = compiled
    ns = thread_ns(run)
    compiled_ns = thread_ns(built)
    facts = {
        "succeeded": status == 0,
        "final_state_equal": equal_state(run["report"], logged["report"]),
        "report_equal": same(run["report"], logged["report"]),
    }
    matched = (all(facts.values()) and plain_status == built_status == 0
               and same(run["report"], built["report"])
               and run["share"]["compiled"] == 0 and parts_add_up(run))
    ratio = ns / compiled_ns if matched and ns and compiled_ns else None
    return facts, ns, ratio


def read_object(path):
    def unique(pairs):
        result = dict(pairs)
        if len(pairs) != len(result):
            raise ValueError("duplicate JSON member")
        return result
    try:
        value = json.loads(path.read_bytes(), object_pairs_hook=unique)
    except ValueError as error:
        raise ValueError(f"invalid {path.name}, see the private work directory") from error
    if not isinstance(value, dict) or not value:
        raise ValueError(f"expected a nonempty object in {path.name}")
    return value


def trial(args):
    work = args.work
    work.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if not k.startswith("PINCH64")}
    binary = args.binary.absolute()

    def invoke(name, *command, timeout=None):
        output = work / (name + ".json")
        with output.open("xb") as out, (work / (name + ".err")).open("xb") as errors:
            status = subprocess.run(command, env=env, stdout=out, stderr=errors,
                                    timeout=timeout, check=False).returncode
        return status, output

    plan = work / "cpu.plan"
    status, planned = invoke("plan", sys.executable, "-I", "-B", HERE / "native_plan.py",
                             args.map, args.image, plan)
    if status:
        raise ValueError("cannot make the plan")
    stats = read_object(planned)

    def play(name, *options, timeout=None):
        status, output = invoke(name, binary, "cartridge", "run", "--fields", str(args.fields),
                                args.rom.absolute(), *options, timeout=timeout)
        run = read_object(output)
        check_live(run, args.fields)
        return status, run

    recording = work / "recording"
    began = time.monotonic()
    logged = play("interpreted", "--record", recording)
    elapsed = time.monotonic() - began
    log = recording / "bus.log"
    receipt = recording / "identity.json"
    identity = read_receipt(receipt)

    compiled = play("compiled", "--plan", plan)
    status, replay = invoke("replay", binary, "cartridge", "bus-replay",
                            "--identity", receipt, "--plan", plan, log)
    counts = read_object(replay) if status == 0 else {}
    if status == 0 and (counts.get("execution") != "untimed"
                        or not same(counts.get("recording"), identity)):
        raise ValueError("expected untimed replay of the same bus recording")
    if not args.keep_log:
        log.unlink()

    conditions = verdict(logged, compiled, identity, (status, counts), args.fields)

    # Host timing cannot withdraw a verdict. Bound even a stuck control, and
    # never substitute the interpreter time that includes recording.
    try:
        control = play("control", timeout=10 + 4 * elapsed)
        facts, ns, ratio = comparison(control, logged, compiled)
    except Exception as error:
        facts = {"succeeded": False, "final_state_equal": False, "report_equal": False,
                 "problem": type(error).__name__}
        ns = ratio = None

    at = position(compiled[1])
    share = compiled[1]["share"]
    return {
        "format": "pinch64-native-trial", "version": 2,
        "passed": all(conditions.values()), "conditions": conditions,
        "contract": CONTRACT, "fields": args.fields, "plan": stats,
        "share": share | at, "threshold_percent": THRESHOLD,
        "compiled_percent": 100 * share["compiled"] / max(at["retired"], 1),
        "recording": identity, "replay_status": status, "replay_ran": counts,
        "control": facts, "interpreted_over_compiled": ratio,
        "thread_cpu_ns": {"interpreted": ns, "compiled": thread_ns(compiled[1]),
                          "interpreted_with_log": thread_ns(logged[1])},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--map", required=True, type=Path)
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--work", required=True, type=Path, help="new private directory")
    parser.add_argument("--fields", required=True, type=int, help="bounded VI field requests")
    parser.add_argument("--keep-log", action="store_true")
    parser.add_argument("rom", type=Path)
    args = parser.parse_args()
    if not 0 < args.fields < 2**32:
        parser.error("--fields requires a positive 32-bit count")
    os.umask(0o077)
    try:
        result = trial(args)
    except (OSError, ValueError, TypeError, KeyError, RecursionError) as error:
        print(f"native_trial.py: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
