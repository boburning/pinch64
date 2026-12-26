#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Try one game's compiled functions against the interpreter, for gate A2.

    native_trial.py --binary PINCH64 --map MAP.toml --image IMAGE --work DIR
        [CONTRACT-OPTIONS] ROM -- RUN-OPTIONS

IMAGE is what the map's offsets refer to: the cartridge image or a derived
one. ROM is what runs. RUN-OPTIONS go to `cartridge run`, such as
`--render --route FILE --fields N`. DIR must be new or empty, except that
`functions` in it may be there from an earlier trial. PINCH64 needs the
features `rdp,native-rsp,hybrid`.

Every run gets the same timing contract, from these options:

    --drawing-percent N          0 to 100       PINCH64_HYBRID_DRAWING
    --rsp-half-ticks N           1 or more      PINCH64_HYBRID_RSP
    --fill-instructions N        0 to 65536     PINCH64_HYBRID_FILL
    --data-fill-instructions N   0 to 65536     PINCH64_HYBRID_DATA_FILL
    --cpu-quarter-ticks N        4 to 65536     PINCH64_HYBRID_CPU

No setting comes from the environment. The output's `flat_contract` is what
the runs reported: null for the runtime's own contract.

1. Compile the map's functions.
2. Run ROM interpreted and write a bus log, with its identity apart from it.
3. Run ROM with the compiled functions, and count what they ran.
4. Replay the log with the compiled functions, and refuse another log.
5. Run ROM interpreted once more without a log. Writing one takes time on the
   emulation thread, so this run is what the compiled one is compared with.

Print one JSON object. `passed` needs all of: both runs succeed, the
final machine state and the whole report of both runs are equal, every
checkpoint matches, the replay ran mostly compiled code, the log is the
recording, and at least 95% of retired instructions ran in compiled
functions in the live run. CPU times are of the emulation thread, once each,
and are not part of it.

Everything in DIR is made from the game. Keep that of a private game private.
The log is removed after the replay unless --keep-log is given.

Exit status: 0 passed, 1 not passed, 2 usage or a step that could not run.
"""
import argparse
from fractions import Fraction
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
# Gate A2's, in percent.
THRESHOLD = 95
# The settings a trial can have: variable, the runtime's own value, and the
# least and the most it takes.
CONTRACT = {"drawing_percent": ("PINCH64_HYBRID_DRAWING", 100, 0, 100),
            "rsp_half_ticks": ("PINCH64_HYBRID_RSP", 3, 1, 2**32 - 1),
            "fill_instructions": ("PINCH64_HYBRID_FILL", 44, 0, 1 << 16),
            "data_fill_instructions": ("PINCH64_HYBRID_DATA_FILL", 44, 0, 1 << 16),
            "cpu_quarter_ticks": ("PINCH64_HYBRID_CPU", 4, 4, 1 << 16)}


class Stop(Exception):
    pass


def environment(**settings):
    """This one without any setting of the runtime, and then `settings`."""
    kept = {name: value for name, value in os.environ.items()
            if not name.startswith(("PINCH64_HYBRID", "PINCH64_BUS_LOG", "PINCH64_FIELD"))}
    return kept | {name: str(value) for name, value in settings.items()}


def check_contract(report, wanted):
    """Refuse a run whose report has not the contract that was asked for. A
    report leaves out the runtime's own."""
    said = report.get("flat_contract") or {}
    for name, (_, usual, _, _) in CONTRACT.items():
        if said.get(name, usual) != wanted[name]:
            raise Stop(f"a run reported {name} {said.get(name, usual)}, not {wanted[name]}")


def thread_seconds(errors, binary):
    """The CPU time of the thread that has the program's name."""
    name = re.escape(Path(binary).name[:15])
    found = re.search(rf'thread cpu ns by name: .*"{name}": (\d+)', errors)
    return int(found[1]) / 1e9 if found else None


def comparison(control, logged, compiled_seconds):
    """What the run without a log says, and the ratio if it did the same.

    `control` and `logged` are what `play` returns, or `control` is why there
    is none. Nothing here is part of the verdict.
    """
    if isinstance(control, str):
        control, problem = (None, {}, None), control
    else:
        problem = None
    status, report, seconds = control
    facts = {
        "succeeded": status == 0,
        "final_state_equal": bool(report.get("state_digest"))
        and report["state_digest"] == logged[1].get("state_digest"),
        "report_equal": problem is None and report == logged[1],
        "problem": problem,
    }
    same = facts["succeeded"] and facts["final_state_equal"] and facts["report_equal"]
    ratio = round(seconds / compiled_seconds, 4) if same and seconds and compiled_seconds else None
    return facts, ratio, seconds


def ran_compiled(errors):
    """The instructions that a replay ran compiled and interpreted."""
    found = re.search(r"hybrid engine: Counters \{ interpreted: (\d+), native: (\d+),", errors)
    return (int(found[2]), int(found[1])) if found else (0, 0)


def verdict(facts):
    """Which conditions hold, from what the steps gave."""
    share = facts["share"]
    retired = share["retired"]
    parts = [share[name] for name in
             ("compiled", "stepped_inside", "stepped_outside", "interpreted")]
    return {
        "runs_succeeded": facts["interpreted_status"] == 0 and facts["compiled_status"] == 0,
        "final_state_equal": bool(facts["interpreted"].get("state_digest"))
        and facts["interpreted"]["state_digest"] == facts["compiled"].get("state_digest"),
        "report_equal": facts["interpreted"] == facts["compiled"],
        "same_instructions": facts["identity"]["retired"] == retired
        and facts["identity"]["faults"] == share["faults"],
        "every_checkpoint_matches": facts["replay_status"] == 0
        and facts["identity"]["checkpoints"] > 0,
        "replay_ran_compiled": facts["replay_ran"][0] > facts["replay_ran"][1],
        "one_start": facts["identity"]["starts"] == 1,
        "parts_add_up": retired > 0 and sum(parts) == retired,
        "share_reached": retired > 0
        and Fraction(100 * share["compiled"], retired) >= THRESHOLD,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", required=True)
    parser.add_argument("--map", required=True, type=Path)
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--keep-log", action="store_true")
    for name, (_, usual, _, _) in CONTRACT.items():
        parser.add_argument("--" + name.replace("_", "-"), type=int, metavar="N", default=usual)
    parser.add_argument("rom", type=Path)
    parser.add_argument("options", nargs="*")
    arguments = parser.parse_args()
    contract = {name: getattr(arguments, name) for name in CONTRACT}
    for name, (_, _, least, most) in CONTRACT.items():
        if not least <= contract[name] <= most:
            parser.error(f"--{name.replace('_', '-')} is from {least} to {most}")
    work, binary = arguments.work, arguments.binary
    work.mkdir(parents=True, exist_ok=True)
    try:
        if any(entry.name != "functions" for entry in work.iterdir()):
            raise Stop("the work directory holds another trial")

        def tool(command, what, **settings):
            done = subprocess.run([str(part) for part in command], text=True,
                                  capture_output=True, env=environment(**settings), check=False)
            if done.returncode:
                raise Stop(f"{what}: {done.stderr.strip()[-2000:]}")
            return done.stdout

        plan = json.loads(tool(
            [sys.executable, "-I", HERE / "native_plan.py", arguments.map, arguments.image,
             work / "plan"], "the plan"))
        built = tool([binary, "cartridge", "native-build", work / "plan", work / "functions"],
                     "compiling").strip()

        def play(name, limit=None, **settings):
            command = [binary, "cartridge", "run", "--format", "json", *arguments.options,
                       str(arguments.rom)]
            with open(work / f"{name}.json", "wb") as out, \
                    open(work / f"{name}.err", "wb") as errors:
                status = subprocess.run(command, stdout=out, stderr=errors, check=False,
                                        timeout=limit, env=environment(**settings)).returncode
            errors = (work / f"{name}.err").read_text(errors="replace")
            try:
                report = json.loads((work / f"{name}.json").read_bytes())
            except (ValueError, RecursionError):
                raise Stop(f"the {name} run gave no report: {errors[-2000:]}") from None
            if not isinstance(report, dict):
                raise Stop(f"the {name} run's report is not an object")
            return status, report, thread_seconds(errors, binary)

        log, identity = work / "bus.log", work / "identity"
        rsp = {"PINCH64_HYBRID_COMPILER": "cranelift"}
        rsp |= {variable: contract[name] for name, (variable, *_) in CONTRACT.items()}
        began = time.monotonic()
        interpreted = play("interpreted", PINCH64_HYBRID="rsp", PINCH64_BUS_LOG=log,
                           PINCH64_BUS_LOG_IDENTITY=identity, **rsp)
        took = time.monotonic() - began
        check_contract(interpreted[1], contract)
        native = {"PINCH64_HYBRID": "native",
                  "PINCH64_HYBRID_FUNCTIONS": work / "functions", **rsp}
        compiled = play("compiled", PINCH64_HYBRID_SHARE=work / "share.json", **native)
        check_contract(compiled[1], contract)
        replay = subprocess.run(
            [binary, "cartridge", "bus-replay", "--identity", str(identity), str(log)],
            text=True, capture_output=True, env=environment(**native), check=False)
        (work / "replay.txt").write_text(replay.stdout + replay.stderr)
        if not arguments.keep_log:
            log.unlink()
        share = json.loads((work / "share.json").read_bytes())
        facts = {
            "interpreted_status": interpreted[0], "interpreted": interpreted[1],
            "compiled_status": compiled[0], "compiled": compiled[1],
            "replay_status": replay.returncode,
            "replay_ran": ran_compiled(replay.stderr),
            "identity": json.loads(identity.read_bytes()), "share": share,
        }
    except (Stop, OSError, ValueError) as problem:
        print(f"native_trial.py: {problem}", file=sys.stderr)
        return 2
    conditions = verdict(facts)
    # The verdict is settled. No fault of this run may keep it from being given.
    try:
        # It does less than the logged run, so it hangs if it takes this long.
        control = play("control", 10 + 4 * took, PINCH64_HYBRID="rsp", **rsp)
    except Exception as problem:  # pylint: disable=broad-except
        control = f"{type(problem).__name__}: {problem}"
    control, ratio, control_seconds = comparison(control, interpreted, compiled[2])
    passed = all(conditions.values())
    functions = share.pop("functions")
    print(json.dumps({
        "format": "pinch64-native-trial", "version": 1, "passed": passed,
        "conditions": conditions, "threshold_percent": THRESHOLD,
        "compiled_percent": round(100 * share["compiled"] / max(share["retired"], 1), 4),
        "flat_contract": facts["compiled"].get("flat_contract"),
        "share": share, "functions_run": len(functions), "plan": plan, "built": built,
        "recording": facts["identity"],
        "replay_ran": dict(zip(("compiled", "interpreted"), facts["replay_ran"])),
        "replay_error": None if replay.returncode == 0 else
        [line for line in replay.stderr.splitlines() if "hybrid engine" not in line][-1:],
        # Reported only. There is no ratio unless the control did the same.
        "thread_cpu_seconds": {
            "interpreted": control_seconds, "compiled": compiled[2],
            "interpreted_with_log": interpreted[2],
        },
        "interpreted_over_compiled": ratio, "control": control,
    }, indent=2))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
