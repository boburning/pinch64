# SPDX-License-Identifier: GPL-3.0-or-later
"""Entrypoint of the immutable installed zipapp."""
import json
import sys

from common import Repo
from checkpoint import lifecycle


def event(repo, payload):
    if payload["hook_event_name"] in ("SubagentStart", "SubagentStop"):
        from review import delegate
        return delegate(repo, payload)
    if payload["hook_event_name"] in ("SessionStart", "PreCompact", "PostCompact", "Interrupt", "SessionEnd"):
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


def main():
    key, action = sys.argv[1:3]
    try:
        repo = Repo()
        if repo.key != key:
            raise ValueError("Different clone")
        if action == "codex":
            payload = json.loads(sys.stdin.buffer.read(8 * 1024 * 1024))
            if not isinstance(payload, dict):
                raise ValueError("Invalid event")
            result = event(repo, payload)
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
