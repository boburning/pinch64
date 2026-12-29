# SPDX-License-Identifier: GPL-3.0-or-later
"""Rank live issue candidates; context and cooperative claims still gate work.

Only GETs are used. Labels and native relationships remain on GitHub; no queue,
capability registry, lease, or inferred acceptance is stored by this command.
"""

from datetime import datetime, timezone
import re

import project_status as status


REPO = "boburning/pinch64"
API = f"repos/{REPO}"
WEB = f"https://github.com/{REPO}"
PRIORITIES = {"priority:now": 0, "priority:next": 1, "priority:later": 2}
NAMES = ("now", "next", "later")
OPEN = f"{API}/issues?state=open&sort=created&direction=asc&per_page=100"
MAX_PAGES = 20
MAX_DEPTH = 32
RECONCILE = "Reconcile unknown selection inputs and rerun next before choosing or starting work."


def utc_now():
    return datetime.now(timezone.utc).isoformat()


def issue_number(url):
    match = re.fullmatch(rf"https://api\.github\.com/{API}/issues/([1-9][0-9]*)", url or "")
    if not match:
        raise ValueError("Missing or non-Pinch64 native parent; inspect its scope")
    return int(match[1])


def checked_issue(item, *, expected=None, local=True):
    if (not isinstance(item, dict) or not status.positive_id(item.get("number"))
            or "pull_request" in item or item.get("state") not in ("open", "closed")
            or not isinstance(item.get("title"), str) or not item["title"].strip()
            or not isinstance(item.get("labels"), list)):
        raise ValueError("Incomplete issue identity or metadata")
    number = item["number"]
    if expected is not None and number != expected:
        raise ValueError("Native relationship returned another issue")
    if local and (item.get("url") != f"https://api.github.com/{API}/issues/{number}"
                  or item.get("html_url") != f"{WEB}/issues/{number}"):
        raise ValueError("Issue identity does not belong to Pinch64")
    status.timestamp(item.get("updated_at"))
    return item


def metadata(item):
    labels = item["labels"]
    if any(not isinstance(x, dict) or not isinstance(x.get("name"), str) for x in labels):
        raise ValueError("Incomplete issue labels")
    labels = {x["name"] for x in labels}
    priorities = labels & PRIORITIES.keys()
    if len(priorities) > 1 or any(x.startswith("priority:") and x not in PRIORITIES for x in labels):
        raise ValueError("Conflicting or unknown priority labels; owner order is unconfirmed")
    children = item.get("sub_issues_summary")
    dependencies = item.get("issue_dependencies_summary")
    for summary, fields in ((children, ("total", "completed")),
                            (dependencies, ("blocked_by", "total_blocked_by", "blocking", "total_blocking"))):
        if not isinstance(summary, dict) or any(type(summary.get(k)) is not int or summary[k] < 0 for k in fields):
            raise ValueError("Native relationship summary missing or incomplete")
    if (children["completed"] > children["total"]
            or dependencies["blocked_by"] > dependencies["total_blocked_by"]
            or dependencies["blocking"] > dependencies["total_blocking"]):
        raise ValueError("Contradictory native relationship summary")
    requested = labels & status.LABEL_STATUSES.keys()
    if len(requested) > 1:
        raise ValueError("Conflicting status requests; inspect reconciliation")
    # REST omits parent_issue_url when no native parent is recorded. The native
    # summary requirements above reject reduced/search payloads, not this absence.
    parent = item.get("parent_issue_url")
    return {
        "priority": PRIORITIES[next(iter(priorities))] if priorities else None,
        "explicit": bool(priorities), "paused": "work:paused" in labels,
        "urgent": "work:urgent" in labels, "parent": issue_number(parent) if parent else None,
        "children": children["total"], "total_blocked_by": dependencies["total_blocked_by"],
        "open_blocked_by": dependencies["blocked_by"],
        "requested_status": status.LABEL_STATUSES[next(iter(requested))] if requested else None,
    }


def parse_skips(values):
    result = {}
    for value in values:
        number, colon, reason = value.partition(":")
        if not colon or not number.isdecimal() or int(number) < 1 or not reason.strip():
            raise ValueError("--skip needs ISSUE:REASON, for example 12:physical Android device unavailable")
        number = int(number)
        if number in result:
            raise ValueError("Each --skip issue needs one explicit reason")
        result[number] = reason.strip()
    return result


def candidates(api, limit=5, skips=()):
    """Return an explained ordering, not a claim or permission to implement."""
    if type(limit) is not int or not 1 <= limit <= 50:
        raise ValueError("--limit must be between 1 and 50")
    skipped = parse_skips(skips)
    output = {
        "schema": 1, "read_started_at": utc_now(), "authority": "Live issue labels and native relationships",
        "candidates": [], "bypassed": [], "initiatives": [], "unknown": [],
        "next_action": RECONCILE,
        "limits": [
            "Candidate ordering only. Read context, authorization, readiness, capabilities, claims and open PRs before work.",
            "Status labels are requests, not confirmed Project state. No free-form capability or claim inference is made.",
            "Reads are not an atomic snapshot. Recheck live priority, pause and ownership before and after claiming.",
            "An overdue claim never grants takeover. A closed completed blocker still needs the required acceptance evidence.",
        ],
    }
    try:
        rows = api.paginate(OPEN, max_pages=MAX_PAGES)
        items = {}
        for row in rows:
            if isinstance(row, dict) and "pull_request" in row:
                continue
            item = checked_issue(row)
            if item["state"] != "open" or item["number"] in items:
                raise ValueError("Open issue membership changed or repeated during pagination; reread")
            items[item["number"]] = item
    except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
        output.update(result="unconfirmed", complete=False, observed_at=utc_now())
        output["unknown"].append({"field": "open_issues", "reason": str(error)})
        return output

    open_numbers = set(items)
    metas, resolved, errors, blockers, dependency_sources = {}, {}, {}, {}, {}
    dependency_states, dependency_consumers = {}, {}

    def fail(number, reason):
        errors.setdefault(number, set()).add(str(reason))

    def get(number):
        if number not in items:
            items[number] = checked_issue(api.rest(f"{API}/issues/{number}"), expected=number)
        if number not in metas:
            metas[number] = metadata(items[number])
        return metas[number]

    def inherit(number, trail=()):
        if number in resolved:
            return resolved[number]
        if number in trail or len(trail) >= MAX_DEPTH:
            raise ValueError("Native parent cycle or excessive depth; inspect hierarchy")
        meta = get(number)
        value = dict(meta, priority_source=number if meta["explicit"] else None,
                     paused_by=number if meta["paused"] else None, ancestors=[])
        if meta["parent"]:
            parent = inherit(meta["parent"], (*trail, number))
            value["ancestors"] = [meta["parent"], *parent["ancestors"]]
            if value["priority"] is None:
                value["priority"], value["priority_source"] = parent["priority"], parent["priority_source"]
            if parent["paused_by"]:
                value["paused_by"] = parent["paused_by"]
        resolved[number] = value
        return value

    for number in sorted(open_numbers):
        try:
            inherit(number)
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            fail(number, error)

    def check_blocker(dependency, consumer):
        url = dependency.get("url") if isinstance(dependency, dict) else None
        identity = re.fullmatch(
            r"https://api\.github\.com/repos/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/issues/([1-9][0-9]*)",
            url) if isinstance(url, str) else None
        source = url if identity else None
        known = int(identity[2]) if identity and identity[1] == REPO else None
        if source:
            dependency_consumers.setdefault(source, set()).add(consumer)
        try:
            checked_issue(dependency, expected=known, local=known is not None)
            if (not identity or int(identity[2]) != dependency["number"]
                    or dependency.get("html_url") != f"https://github.com/{identity[1]}/issues/{identity[2]}"):
                raise ValueError("Incomplete blocker identity")
            observed = (dependency["state"], dependency.get("state_reason"))
            if source in dependency_states and observed != dependency_states[source]:
                raise ValueError("Blocker state or disposition changed during task selection")
            if known is not None:
                current = metadata(dependency)
                if known in items and any(dependency.get(key) != items[known].get(key)
                                          for key in ("state", "state_reason")):
                    raise ValueError("Blocker state or disposition changed during task selection")
                if known in metas and current != metas[known]:
                    raise ValueError("Blocker metadata changed during task selection")
                items.setdefault(known, dependency)
                metas.setdefault(known, current)
            dependency_states.setdefault(source, observed)
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            if known is not None:
                fail(known, f"Later dependency observation is unconfirmed: {error}")
            for affected in dependency_consumers.get(source, set()):
                fail(affected, f"Unconfirmed prerequisite observation at {source}: {error}")
            raise
        return known

    for number in sorted(open_numbers):
        if number in errors:
            continue
        meta = resolved[number]
        blockers[number] = []
        dependency_sources[number] = set()
        if not meta["total_blocked_by"]:
            continue
        try:
            related = api.paginate(f"{API}/issues/{number}/dependencies/blocked_by?per_page=100",
                                   max_pages=MAX_PAGES)
            if len(related) != meta["total_blocked_by"]:
                raise ValueError("Blocker list differs from its summary; refresh task selection")
            seen, active = set(), 0
            for dependency in related:
                known = check_blocker(dependency, number)
                if known is not None:
                    dependency_sources[number].add(known)
                url = dependency.get("url")
                if url in seen:
                    raise ValueError("Duplicate native blocker")
                seen.add(url)
                active += dependency["state"] == "open"
                local = url.startswith(f"https://api.github.com/{API}/issues/")
                dep = dependency["number"]
                if local and dependency["state"] == "open" and dep not in open_numbers:
                    raise ValueError("Open blocker missing from the open-issue listing; refresh task selection")
                if dependency["state"] == "open" or dependency.get("state_reason") != "completed":
                    blockers[number].append({
                        "issue": dep, "url": dependency["html_url"], "local": local,
                        "state": dependency["state"], "state_reason": dependency.get("state_reason"),
                        "reason": "open prerequisite" if dependency["state"] == "open" else
                        "closed without completed disposition; required outcome needs reconciliation",
                    })
            if active != meta["open_blocked_by"]:
                raise ValueError("Open blocker count changed; refresh task selection")
        except (RuntimeError, ValueError, KeyError, TypeError, OSError) as error:
            fail(number, error)

    def visit(number, trail=(), done=None):
        if done is None:
            done = set()
        if number in trail:
            for member in trail[trail.index(number):]:
                fail(member, "Native dependency cycle; inspect required outcomes")
            return
        if number in done or len(trail) >= MAX_DEPTH:
            if len(trail) >= MAX_DEPTH:
                fail(number, "Dependency depth exceeds bounded selection; inspect required outcomes")
            return
        done.add(number)
        for dep in blockers.get(number, []):
            if dep["local"] and dep["state"] == "open":
                visit(dep["issue"], (*trail, number), done)

    for number in sorted(open_numbers):
        visit(number)

    # A later relationship read may contradict a cached ancestor or prerequisite.
    # Invalidate every dependent observation before deriving any rank promotions,
    # including explicit child priorities (an ancestor may now be paused).
    changed = True
    while changed:
        changed = False
        for number in sorted(open_numbers - errors.keys()):
            sources = set(resolved.get(number, {}).get("ancestors", []))
            sources.update(dependency_sources.get(number, set()))
            uncertain = sorted(sources & errors.keys())
            if uncertain:
                fail(number, "Selection depends on unconfirmed issue metadata: " +
                     ", ".join(f"#{source}" for source in uncertain))
                changed = True

    effective = {n: dict(m, unblocks=[]) for n, m in resolved.items() if n in open_numbers}
    for origin in sorted(open_numbers):
        if origin in errors or origin not in effective or effective[origin]["paused_by"]:
            continue
        priority = resolved[origin]["priority"]
        if priority is None:
            continue
        pending, seen = [origin], {origin}
        while pending:
            current = pending.pop()
            for dep in blockers.get(current, []):
                number = dep["issue"]
                if not dep["local"] or dep["state"] != "open" or number in seen:
                    continue
                seen.add(number)
                if number in errors or number not in effective or effective[number]["paused_by"]:
                    continue
                target = effective[number]
                # Explicit issue priority is an owner choice, including demotion.
                # Do not promote through an explicit lower-priority prerequisite.
                if target["explicit"] and target["priority"] > priority:
                    continue
                if not target["explicit"] and (target["priority"] is None or target["priority"] > priority):
                    target["priority"] = priority
                    target["priority_source"] = resolved[origin]["priority_source"]
                if target["priority"] == priority:
                    target["unblocks"].append(origin)
                pending.append(number)

    def rank(number):
        meta = effective[number]
        return (not meta["urgent"], meta["priority"] if meta["priority"] is not None else 3,
                not bool(meta["unblocks"]), number)

    unranked = 0
    for number in sorted(effective, key=rank):
        if number in errors:
            continue
        meta, item = effective[number], items[number]
        source = meta["priority_source"]
        view = {
            "issue": number, "title": item["title"], "url": item["html_url"],
            "priority": NAMES[meta["priority"]] if meta["priority"] is not None else None,
            "priority_source": None if source is None else {
                "issue": source, "url": items[source]["html_url"], "updated_at": items[source]["updated_at"]},
            "urgent": meta["urgent"], "updated_at": item["updated_at"],
            "requested_status": meta["requested_status"], "ancestors": meta["ancestors"],
            "unblocks": sorted(set(meta["unblocks"])),
            "next_context": f"python3 -I tools/ci/project_work.py context {number} --defer-closed-ci",
        }
        reasons = []
        if meta["paused_by"]:
            reasons.append(f"Paused by #{meta['paused_by']}; urgency and child priority do not override pause")
        if number in skipped:
            reasons.append("Runner bypass: " + skipped[number])
        if blockers.get(number):
            view["blockers"] = blockers[number]
            reasons.append("Required outcomes remain open or unconfirmed; inspect blockers first")
        if reasons:
            view["reasons"] = reasons
            output["bypassed"].append(view)
        elif meta["priority"] is None and not meta["urgent"]:
            unranked += 1
        elif meta["children"]:
            view["reasons"] = ["Parent rollup: inspect its Current work for a bounded slice; do not claim the entire initiative"]
            output["initiatives"].append(view)
        else:
            view["reasons"] = [
                "Explicit emergency label; verify incident scope and authorized response" if meta["urgent"] else
                "Explicit issue priority" if meta["explicit"] else "Inherited initiative or prerequisite priority",
                "Unblocks " + ", ".join(f"#{n}" for n in view["unblocks"]) if view["unblocks"] else
                "No unresolved native prerequisite observed; semantic readiness and ownership remain unchecked",
            ]
            output["candidates"].append(view)
    total = len(output["candidates"])
    bypassed, initiatives = len(output["bypassed"]), len(output["initiatives"])
    output["candidates"] = output["candidates"][:limit]
    output["bypassed"] = output["bypassed"][:limit]
    output["initiatives"] = output["initiatives"][:limit]
    for number, reasons in sorted(errors.items()):
        output["unknown"].append({"issue": number, "url": f"{WEB}/issues/{number}", "reasons": sorted(reasons)})
    for number in sorted(skipped.keys() - open_numbers):
        output["unknown"].append({"issue": number, "reason": "--skip issue was not in the observed open backlog"})
    output.update(
        result="unconfirmed" if output["unknown"] else "candidates" if output["candidates"] else "no_candidates",
        complete=not output["unknown"],
        observed_at=utc_now(), counts={"open_issues": len(open_numbers), "ranked_candidates": total,
                                     "omitted_candidates": max(0, total - limit), "unranked": unranked,
                                     "bypassed": bypassed, "omitted_bypassed": max(0, bypassed - limit),
                                     "initiatives": initiatives, "omitted_initiatives": max(0, initiatives - limit)},
        next_action=RECONCILE if output["unknown"] else
                    "Read the leading candidate's context and verify its current scope, claims and capability needs; "
                    "otherwise reconcile a high-value blocker or pause when no authorized useful work remains.",
    )
    return output
