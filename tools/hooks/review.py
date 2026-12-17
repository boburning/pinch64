# SPDX-License-Identifier: GPL-3.0-or-later
"""Give role hints and flag missing report sections without evaluating findings."""
import re

from checkpoint import record
from common import digest, locked, read, save
from workspace import context

ROLES = {
    "reviewer": "Stay non-writing. Assess the exact candidate against accepted policy. Report findings and limits.",
    "worker": "Respect assigned paths and ownership. Report changes and checks.",
    "divergence": "Locate the first failing observation and compare independent evidence.",
    "performance": "Identify baseline, workload and comparable measurements.",
    "verification": "Report requested checks, actual host and backend coverage and gaps.",
}


def delegate(repo, payload):
    event = payload["hook_event_name"]
    agent = digest(payload["agent_id"].encode())
    with locked(repo.home):
        parent = record(repo, payload["session_id"])
        path = parent.with_name(parent.stem + "-" + agent + ".json")
        if event == "SubagentStart":
            role = (payload.get("agent_type") or "").strip().lower().replace("-", "_")
            if role in {"review", "code_review", "code_reviewer", "independent_reviewer"}:
                role = "reviewer"
            save(path, {"role": role if role in ROLES else "other"})
            # A generic agent can receive a review assignment solely in its prompt.
            # Don't read prompts or infer approval from a profile name.
            instructions = ROLES.get(role, "Respect assigned scope. If assigned to review, "
                                     "stay non-writing and assess the exact candidate independently.")
            return context(event, instructions)
        state = read(path)
        report = payload.get("last_assistant_message") or ""
        fields = {item.lower() for item in re.findall(
            r"(?im)^\s*(?:#+\s*|[-*]\s*)?\**(findings|checks|blockers|scope)\b", report)}
        state.update(stopped=True, fields=sorted(fields))
        save(path, state)
        if not {"checks", "blockers"} <= fields:
            return {"systemMessage": "Confirm delegated checks and blockers before relying on this report."}
        return {}
