# SPDX-License-Identifier: GPL-3.0-or-later
"""Observe identifiable commands. Only trust structured execution metadata."""
import re
import shlex
import time
from pathlib import Path

from checkpoint import candidate, record
from common import digest, git, locked, read, save


def classify(command):
    if re.search(r"[;&|<>\n`$]", command):
        return None
    try:
        args = shlex.split(command)
    except ValueError:
        return None
    return category_for(args)


def category_for(args):
    if len(args) < 2 or set(args) & {"--help", "-h", "--version", "--list", "--no-run", "--dry-run"}:
        return None
    exe = Path(args[0]).name
    if "case" in args and args[args.index("case"):][:2] == ["case", "run"] and (
            exe in ("pinch64", "pinch64-headless") or
            (args[:2] == ["cargo", "run"] and "pinch64-headless" in args)):
        if any(Path(arg).name == "mismatch-control.json" for arg in args):
            return "negative control"
        return "diagnostic"
    if exe == "cargo":
        if args[1] == "fmt" and "--check" in args:
            return "rustfmt"
        if args[1] in ("test", "clippy"):
            return args[1]
    if exe in ("python", "python3"):
        while args[1:2] in (["-I"], ["-B"]):
            args = args[:1] + args[2:]
        if args[1:2] == ["tools/hooks/run.py"]:
            return None
        if args[1:3] == ["-m", "unittest"]:
            return "unittest"
        if args[1:2] == ["tools/skills/maintain.py"]:
            return "skills"
        if args[1:2] == ["tools/ci/wait_for_ci.py"]:
            return "CI wait"
    return None


def outcome(response):
    if not isinstance(response, dict):
        return "unknown"
    # Some clients send only terminal text. Never parse it as status, even
    # when the check prints a structured response of its own.
    fields = [response]
    if "metadata" in response:
        if not isinstance(response["metadata"], dict):
            return "unknown"
        fields.append(response["metadata"])
    if any(item.get(key) is True for item in fields
           for key in ("interrupted", "timed_out", "timedOut")):
        return "interrupted"
    codes = [item[key] for item in fields for key in ("exit_code", "exitCode")
             if key in item and item[key] is not None]
    if codes:
        if any(type(code) is not int or code != codes[0] for code in codes):
            return "unknown"
        return "failed" if codes[0] else "passed"
    if any(item.get(key) is not None for item in fields for key in ("session_id", "sessionId")):
        return "running"
    return "unknown"


def check_key(cwd, args):
    return digest((str(Path(cwd).resolve()) + "\0" + shlex.join(args)).encode())


def wrapper_args(command):
    if "tools/hooks/run.py" not in command or re.search(r"[;&|<>\n`$]", command):
        return None
    try:
        args = shlex.split(command)
    except ValueError:
        return None
    if not args or Path(args.pop(0)).name not in ("python", "python3"):
        return None
    while args and args[0] in ("-I", "-B"):
        args.pop(0)
    if args[:1] != ["tools/hooks/run.py"]:
        return None
    return args[1:]


def observe(repo, payload):
    tool = payload["tool_name"]
    before = payload["hook_event_name"] == "PreToolUse"
    command = payload["tool_input"]["command"]
    edit = tool == "apply_patch"
    category = None if edit else classify(command)
    wrapper = None if edit else wrapper_args(command)
    if not wrapper and not category and (not edit or before):
        return
    cwd = payload["tool_input"].get("cwd") or payload.get("cwd") or repo.root
    if not Path(cwd).resolve().is_relative_to(repo.root):
        return
    turn = payload["turn_id"]
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        obj = read(path)
        if wrapper:
            key = check_key(cwd, wrapper)
            call = payload["tool_use_id"]
            pending = obj.setdefault("wrappers", {})
            if before:
                pending[key] = {"call": call, "turn": turn}
            elif pending.get(key, {}).get("call") == call:
                pending.pop(key)
            for check in obj.get("checks", {}).values():
                if check.get("wrapper") == call and check["turn"] == turn and not before:
                    check["observed"] = True
        elif edit:
            obj["edit_turn"] = turn
        else:
            key = check_key(cwd, shlex.split(command))
            checks = obj.setdefault("checks", {})
            prior = checks.get(key, {})
            call = payload["tool_use_id"]
            if before:
                result = "running"
            elif prior.get("call") != call:
                return
            else:
                result = outcome(payload.get("tool_response"))
                if category == "negative control":
                    result = "inspect expected mismatch"
            fingerprint = candidate(repo)
            if not before and prior["input"] != fingerprint:
                result = "stale"
            checks[key] = dict(kind=category, status=result, input=fingerprint,
                               time=time.time(), call=call, turn=turn)
            if len(checks) > 48:
                del checks[min(checks, key=lambda k: checks[k]["time"])]
        save(path, obj)


def suggest(repo):
    from select_checks import documentation_only
    raw = git("diff", "--raw", "-z", "--no-renames", "--no-ext-diff",
              "--ignore-submodules=none", "HEAD", "--", cwd=repo.root)
    if documentation_only(raw) and not git("ls-files", "--others", "--exclude-standard", cwd=repo.root):
        return "Check documentation links and whitespace."
    paths = raw.split(b"\0")[1::2] + git("ls-files", "--others", "--exclude-standard", "-z", cwd=repo.root).split(b"\0")
    advice = ["Check formatting and affected tests."]
    for keys, message in [
            ((b"skills/",), "Run skill maintenance."),
            ((b"tools/",), "Run affected Python tests."),
            ((b"cpu", b"rsp", b"core/"), "Check regressions and conformance."),
            ((b"rdp", b"graphics", b"render"), "Check renderer fixtures."),
            ((b"qt/",), "Check the Qt adapter and native player."),
            ((b".github/", b"AGENTS.md"), "Verify workflow and policy review.")]:
        if any(key in path for key in keys for path in paths):
            advice.append(message)
    return " ".join(advice)


def completion(repo, payload):
    turn = payload["turn_id"]
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        obj = read(path)
        checks = list(obj.get("checks", {}).values())
        edited = obj.get("edit_turn") == turn
        explicit = [c for c in checks if c.get("observed") and c["turn"] == turn
                    and c.get("continue_once")]
        if obj.pop("wrappers", None) or explicit:
            for check in explicit:
                check.pop("continue_once")
            save(path, obj)
        if payload.get("permission_mode") == "plan" or payload.get("stop_hook_active"):
            return {}
        if not edited and not any(check["turn"] == turn for check in checks):
            return {}
        current = candidate(repo)
        outstanding = set()
        for check in checks:
            status = check["status"] if current == check["input"] else "stale"
            if status != "passed":
                outstanding.add(check["kind"] + " " + status)
        notes = obj.get("notes", {})
        if notes.get("findings"):
            outstanding.add("review findings recorded")
        if not outstanding and checks:
            return {}
        requested = any(c["status"] == "failed" and c["input"] == current
                        and c["kind"] not in ("CI wait", "negative control") for c in explicit)
        if edited and requested and obj.get("continued") != turn:
            obj["continued"] = turn
            save(path, obj)
            return {"decision": "block", "reason": "Recheck the observed local failure within task scope."}
        summary = ", ".join(sorted(outstanding)) or "No observed check for these edits"
        if any(item.endswith(" unknown") for item in outstanding):
            return {"systemMessage": summary + ". Check the process exit status directly. "
                    "For recorded results use python3 -I tools/hooks/run.py -- COMMAND."}
        return {"systemMessage": summary + ". " + suggest(repo)}
