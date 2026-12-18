# SPDX-License-Identifier: GPL-3.0-or-later
"""Entrypoint of the immutable installed zipapp."""
import json
import sys


def routine_read(payload):
    """Skip discovery only when neither observer has work. Never skip shell composition."""
    if payload.get("tool_name") != "Bash" or payload["hook_event_name"] not in (
            "PreToolUse", "PostToolUse"):
        return False
    command = payload["tool_input"]["command"]
    if any(c in command for c in ";&|<>\n`$\\"):
        return False
    words = command.split(None, 2)
    if words[:1] == ["git"]:
        return len(words) > 1 and words[1] in {
            "status", "log", "diff", "show", "rev-parse", "ls-files", "grep",
        }
    return bool(words) and words[0] in {"pwd", "ls", "cat", "head", "tail", "wc", "rg", "grep"}


def event(repo, payload):
    if payload["hook_event_name"] in ("SubagentStart", "SubagentStop"):
        from review import delegate
        return delegate(repo, payload)
    if payload["hook_event_name"] in ("SessionStart", "PreCompact", "PostCompact", "Interrupt", "SessionEnd"):
        from checkpoint import lifecycle
        return lifecycle(repo, payload)
    if payload["hook_event_name"] in ("PreToolUse", "PostToolUse"):
        from verification import observe
        observe(repo, payload)
    if payload["hook_event_name"] == "Stop":
        from verification import completion
        return completion(repo, payload)
    if payload["hook_event_name"] == "PreToolUse":
        from protection import inspect
        warning = inspect(repo, payload)
        return {"systemMessage": warning} if warning else {}
    return {}


def local(key, argv):
    """Explicit user commands must propagate real exits, unlike advisory hooks."""
    from checkpoint import checkpoint_options, manual
    from common import Repo
    repo = Repo()
    if repo.key != key:
        sys.exit("Different clone")
    try:
        if argv[:1] == ["run"]:
            from run import main as runner
            return runner(argv[1:])
        if argv[:1] == ["checkpoint"]:
            import argparse
            parser = argparse.ArgumentParser()
            checkpoint_options(parser)
            args = parser.parse_args(argv[1:])
            return manual(repo, args)
        sys.exit("Use pinch64-hooks run or checkpoint")
    except ValueError as error:
        sys.exit(str(error))


def main():
    key, action = sys.argv[1:3]
    if action == "local":
        return local(key, sys.argv[3:])
    try:
        if action == "codex":
            payload = json.loads(sys.stdin.buffer.read(8 * 1024 * 1024))
            if not isinstance(payload, dict):
                raise ValueError("Invalid event")
            if routine_read(payload):
                return 0
        from common import Repo
        repo = Repo()
        if repo.key != key:
            raise ValueError("Different clone")
        if action == "codex":
            from checkpoint import InvalidCheckpoint
            try:
                result = event(repo, payload)
            except InvalidCheckpoint:
                result = {"systemMessage": "Pinch64 checkpoint unavailable. Inspect local state before clearing."}
            if result:
                print(json.dumps(result))
        else:
            from git_hooks import run
            return run(repo, action)
    except Exception:
        # Never echo a payload, command, path or diagnostic into a chat.
        message = "Pinch64 hook unavailable. Check local installation with doctor."
        if action == "codex":
            print(json.dumps({"systemMessage": message}))
        else:
            print(message, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
