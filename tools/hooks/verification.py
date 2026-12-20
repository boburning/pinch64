# SPDX-License-Identifier: GPL-3.0-or-later
"""Tool notifications supply advisory hints only. No process or turn verdicts."""
import re
import shlex
from pathlib import Path

from checkpoint import history, load, record, refresh
from common import digest, git, locked, save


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


def hints(payload):
    if payload["tool_name"] == "apply_patch":
        return {"edit"} if payload["hook_event_name"] == "PostToolUse" else set()
    command = payload["tool_input"]["command"]
    if ("tools/hooks/run.py" in command or '"$hooks" run ' in command
            or ("pinch64-hooks" in command and " run " in command)):
        return {"runner"}
    kind = classify(command)
    if not kind:
        return set()
    if kind == "negative control":
        return {"negative control"}
    result = {"direct"}
    response = payload.get("tool_response")
    if payload["hook_event_name"] == "PostToolUse" and isinstance(response, dict):
        for source in (response, response.get("metadata")):
            if not isinstance(source, dict):
                continue
            if any(source.get(k) is True for k in ("interrupted", "timed_out", "timedOut",
                                                  "cancelled", "timeout")):
                result.add("interruption")
            if any(type(source.get(k)) is int and source[k] != 0 for k in ("exit_code", "exitCode")):
                result.add("failure")
    return result


def observe(repo, payload):
    flags = hints(payload)
    if not flags:
        return
    cwd = payload["tool_input"].get("cwd") or payload.get("cwd") or repo.root
    if not Path(cwd).resolve().is_relative_to(repo.root):
        return
    turn = digest(payload["turn_id"].encode())
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        obj = load(path)
        activity = obj.setdefault("activity", [])
        # Hints can accumulate, never clear evidence or claim a runner.
        for item in activity:
            if item[0] == turn:
                flags.update(item[1:])
                activity.remove(item)
                break
        activity.append([turn, *sorted(flags)])
        if len(activity) > 48:
            activity.pop(0)
            obj["retired"] = True
        if obj.get("runs"):
            refresh(repo, obj)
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
            ((b"crates/pinch64-slint/",), "Check Slint controls and the native player."),
            ((b"crates/pinch64-player/",), "Run the standalone player service tests."),
            ((b".github/", b"AGENTS.md"), "Verify workflow and policy review.")]:
        if any(key in path for key in keys for path in paths):
            advice.append(message)
    return " ".join(advice)


def completion(repo, payload):
    if payload.get("permission_mode") == "plan" or payload.get("stop_hook_active"):
        return {}
    with locked(repo.home):
        path = record(repo, payload["session_id"])
        obj = load(path)
        turn = digest(payload["turn_id"].encode())
        flags = next((item[1:] for item in obj.get("activity", []) if item[0] == turn), [])
        if not flags:
            return {}
        notes = []
        if "direct" in flags:
            notes.append('Direct check outcome unknown. Inspect the exit or use '
                         '"$(git rev-parse --path-format=absolute --git-common-dir)/pinch64-hooks" '
                         'run -- COMMAND.')
        if "failure" in flags:
            notes.append("Possible failure reported.")
        if "interruption" in flags:
            notes.append("Possible interruption reported.")
        if "negative control" in flags:
            notes.append("Negative control — inspect expected mismatch.")
        if "runner" in flags:
            notes.append("Verify this invocation's exit directly.")
        if obj.get("runs"):
            refresh(repo, obj)
            save(path, obj)
        if summary := history(obj):
            notes.append(summary)
        if obj.get("notes", {}).get("findings"):
            notes.append("Review findings recorded.")
        if "edit" in flags:
            notes.append(suggest(repo))
        return {"systemMessage": " ".join(notes)} if notes else {}
