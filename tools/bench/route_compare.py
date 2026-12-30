#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare when one route's actions happened in two `cartridge run --route` reports.

Each input is the JSON report of one `cartridge run --route FILE --format json`
run, saved from its standard output. Both runs take the same route file and
cartridge image. The first is the reference, the second the candidate.

`--same-actions` also takes the reports of two route files, such as a route
and a copy of it with idle requests added, if both list the same actions:
the same names and kinds in the same order. The result then says that the
route files differ. It says nothing of how far their input is the same.

The alignment action is `--align NAME`, or else the action that both runs
matched with the earliest request in the reference. Its offset, the
candidate's request minus the reference's, is taken from every candidate
request. Each other action must then be within `--window` requests of the
reference. `--align` leaves out the actions that the reference matched at
an earlier request than the alignment action, wherever they are in the
file. Nothing else is left out. A run that stopped before its route's end
fails, and so does an alignment action that either run matched at its armed
request, whose request is no time to align at.

`--earlier` is for a candidate that is meant to run faster. An action may
then come any number of requests sooner than the reference, a later one
must still be within the window, and a pair of actions that changed order
fails the comparison. So does an action that is sooner than the window
and that the candidate matched at its armed request.

Reported and never judged: the timing profiles and their handovers, the
aligned difference in ticks, launch settings that differ between the runs,
pairs of actions that changed order unless `--earlier` is given, and
`at_arming`, an action matched at its armed request, whose picture was
already showing, so that its request says when it was armed and not when
the picture appeared.

The result is evidence within the window only. It never shows that either
machine is exact or accurate. Reports of a private game and the table are
private. `--counts-only` prints no action name and no digest.

Exit status: 0 pass, 1 the comparison failed, 2 usage or an input that is
not a comparable report.
"""
import argparse
import json
from pathlib import Path
import re
import sys

FORMAT = "pinch64-route-comparison"
VERSION = 1
LIMIT = 64 * 1024 * 1024
U32 = 2**32 - 1
U64 = 2**64 - 1
SHA256 = re.compile("[0-9a-f]{64}")
NAME = re.compile("[a-z0-9_-]{1,32}")
GRID = re.compile("([1-9][0-9]?)x([1-9][0-9]?)")
ROUTE_STATUSES = ("completed", "wait_timed_out", "mark_missed", "budget_exhausted",
                  "halted", "interrupted")
ACTION_STATUSES = {"wait": ("matched", "timed_out", "pending", "not_armed"),
                   "mark": ("matched", "missed", "pending", "not_armed")}
WINDOW = re.compile("0|[1-9][0-9]{0,9}")
JUDGED = ("within", "outside", "not_reached", "reference_missing")
# The verdicts that rest on a request of each run.
MEASURED = ("aligned", "within", "earlier", "outside")
# The run ended before the route did, so later input was not used.
STOPPED = ("wait_timed_out", "budget_exhausted", "halted", "interrupted")


class Refusal(ValueError):
    """An input that cannot be compared. The text has no name and no digest."""


class PrivateParser(argparse.ArgumentParser):
    def error(self, message):
        # argparse can quote private arguments on a typo.
        self.print_usage(sys.stderr)
        self.exit(2, "invalid arguments, see --help\n")


def matches(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def unsigned(value, limit, what):
    if type(value) is not int or not 0 <= value <= limit:
        raise Refusal(f"{what} is not an unsigned integer in range")
    return value


def read_bytes(path, limit=None):
    """Bound each report or companion log without quoting a private path."""
    if limit is None:
        limit = LIMIT
    try:
        if not path.is_file():
            raise Refusal("expected a regular file")
        with path.open("rb") as source:
            data = source.read(limit + 1)
    except Refusal:
        raise
    except MemoryError:
        raise Refusal("too large to read into memory") from None
    except (OSError, ValueError):
        raise Refusal("could not read the file") from None
    if len(data) > limit:
        raise Refusal(f"larger than {limit} bytes")
    return data


def load(path):
    """Read one bounded JSON document without duplicate members."""
    return parse(read_bytes(path))


def parse(data):
    """Parse the same bytes that a caller has read and checked."""
    def unique(pairs):
        members = dict(pairs)
        if len(members) != len(pairs):
            raise Refusal("a member is given twice")
        return members

    def constant(_):
        raise Refusal("a number is not finite")

    try:
        return json.loads(data.decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
    except Refusal:
        raise
    except MemoryError:
        raise Refusal("too large to read into memory") from None
    except (ValueError, RecursionError):
        raise Refusal("not one valid JSON document in UTF-8") from None


def program_of(report):
    """Check the v2 envelope of either a route or a script replay."""
    if (not isinstance(report, dict) or report.get("format") != "pinch64-cartridge-run"
            or type(report.get("version")) is not int or report["version"] != 2):
        raise Refusal("not a version 2 cartridge run report")
    program = report.get("cartridge_sha256")
    if not matches(SHA256, program):
        raise Refusal("no cartridge SHA-256")
    return program


# All fast versions list the same costs. They differ in what SP DMA reads, and
# the last in what CACHE takes.
PROFILES = (("exact", 1), ("fast", 1), ("fast", 2), ("fast", 3), ("fast", 4))


def profile_name(profile):
    """Fixed profiles in the product core. Research settings are not aliases."""
    if (not isinstance(profile, dict) or profile.keys() != {"name", "version", "costs"}
            or type(profile["version"]) is not int
            or (profile["name"], profile["version"]) not in PROFILES):
        raise Refusal("unknown timing profile or version")
    costs = profile["costs"]
    expected = {} if profile["name"] == "exact" else {
        "slice_ticks": 3072, "burst_instruction_ticks": 1, "line_fill_ticks": 44, "rsp_half_ticks": 3}
    if costs != expected or any(type(n) is not int for n in costs.values()):
        raise Refusal("costs disagree with the timing profile")
    return profile["name"]


def timing_of(report):
    """Timing of a route or a cold replay of its resolved script.

    Both start at boot. Only the Snap Station can restart a route. With
    one host choice, the machine can switch only once per boot.
    """
    route = report.get("route")
    if "timing" not in report and not (isinstance(route, dict) and "timing" in route):
        # The old renderer label could say exact even after a switch.
        return None
    timing = report.get("timing")
    if (not isinstance(timing, dict) or timing.keys() != {"schema", "requested", "effective"}
            or type(timing["schema"]) is not int or timing["schema"] != 1):
        raise Refusal("invalid timing record or schema")
    # Compare JSON types too. In Python, true == 1 == 1.0.
    if isinstance(route, dict) and (json.dumps(route.get("timing"), sort_keys=True)
                                    != json.dumps(timing, sort_keys=True)):
        raise Refusal("route timing disagrees with the run")
    requested = profile_name(timing["requested"])
    history, rows = timing["effective"], report.get("fields")
    if (not isinstance(rows, list) or not isinstance(history, list)
            or bool(rows) != bool(history) or "state" in report):
        raise Refusal("invalid timing history for a cold run")
    active, previous, resets = None, -1, []
    contract = "exact" if history else "none"
    for boundary in history:
        if not isinstance(boundary, dict) or boundary.keys() != {"event", "request", "ticks", "profile"}:
            raise Refusal("invalid timing boundary")
        name = profile_name(boundary["profile"])
        event = boundary["event"]
        # A reset can precede an interrupted request which has no row.
        trailing = event == "reset" and isinstance(route, dict) and route.get("status") == "interrupted"
        request = unsigned(boundary["request"], len(rows) if trailing else len(rows) - 1, "timing request")
        ticks = unsigned(boundary["ticks"], U64, "timing ticks")
        if event == "switch":
            if (request < previous or active != "exact" or name != "fast"
                    or boundary["profile"] != timing["requested"]):
                raise Refusal("inconsistent timing switch")
            start = 0 if request == previous else field_ticks(rows, request - 1)
            if not start <= ticks <= field_ticks(rows, request):
                raise Refusal("timing switch outside its request")
            contract = "mixed"
        elif event == "boot" and active is None and (request, ticks, name) == (0, 0, "exact"):
            pass
        elif (event == "reset" and active is not None and request > previous
              and (ticks, name) == (0, "exact")):
            resets.append(request)
        else:
            raise Refusal("inconsistent timing history")
        active, previous = name, request
    station = report.get("snap_station", {})
    recorded = station.get("resets_before", []) if isinstance(station, dict) else None
    if recorded != resets or any(type(n) is not int for n in recorded):
        raise Refusal("timing resets disagree with the run")
    # An unmatched field still bounds later switches. Only an observed
    # console reset starts the guest clock over between requests.
    restarts = set(resets)
    last = 0
    for request in range(len(rows)):
        ticks = field_ticks(rows, request)
        if ticks < last and request not in restarts:
            raise Refusal("guest ticks go back without a timing reset")
        last = ticks
    if (report.get("timing_contract") != contract
            or report.get("engine", "exact") != (active or "exact")):
        raise Refusal("timing history disagrees with the contract or final engine")
    return timing


def field_ticks(rows, request):
    row = rows[request]
    if (not isinstance(row, dict) or type(row.get("index")) is not int
            or row["index"] != request + 1):
        raise Refusal("missing or misnumbered request in timing history")
    return unsigned(row.get("ticks"), U64, "guest ticks")


def exact_reference(report):
    """Old v2 reports can lack both labels. Keep checking build provenance."""
    return report.get("timing_contract", "exact") == "exact" and report.get("engine", "exact") == "exact"


def route_of(report):
    """Check a report's types and return what the comparison reads."""
    program = program_of(report)
    route, source = report.get("route"), report.get("input")
    if not isinstance(route, dict):
        raise Refusal("no route: not the report of a --route run")
    digest, grid, status, listed = (route.get(key) for key in ("sha256", "grid", "status", "actions"))
    if not matches(SHA256, digest):
        raise Refusal("no route SHA-256")
    if (not isinstance(source, dict) or source.get("source") != "route"
            or source.get("route_sha256") != digest):
        raise Refusal("the input is not the reported route")
    sides = GRID.fullmatch(grid) if isinstance(grid, str) else None
    if sides is None or not all(1 <= int(side) <= 64 for side in sides.groups()):
        raise Refusal("invalid route grid")
    if not isinstance(status, str) or status not in ROUTE_STATUSES:
        raise Refusal("unknown route status")
    if not isinstance(listed, list):
        raise Refusal("no route actions")
    actions = []
    for number, action in enumerate(listed, 1):
        try:
            actions.append(action_of(action))
        except Refusal as error:
            raise Refusal(f"action {number}: {error}") from None
    if len({action["name"] for action in actions}) != len(actions):
        raise Refusal("an action name is listed twice")
    timing = timing_of(report)
    if timing is None:
        # Legacy reports lack the history tying clock restarts to boots.
        seen = sorted((action["request"], action["ticks"]) for action in actions
                      if action["request"] is not None)
        for (request, ticks), (later, after) in zip(seen, seen[1:]):
            if after < ticks or (later == request and after != ticks):
                raise Refusal("the ticks of the matched actions do not follow their requests")
    else:
        rows = report["fields"]
        for action in actions:
            if action["request"] is not None and (
                    action["last_request"] >= len(rows)
                    or rows[action["request"]]["ticks"] != action["ticks"]):
                raise Refusal("matched action disagrees with the timing history")
    check_run(status, actions)
    return {"program": program, "route": digest, "grid": grid, "status": status, "actions": actions,
            "setup": setup_of(report), "timing": timing}


def check_run(status, actions):
    """Refuse what the route runner cannot report (`Runner::observe` and `report`)."""
    # Only the current segment's actions are armed, and the next segment
    # starts at the request after its wait's matching row.
    start, over = 0, False
    for number, action in enumerate(actions, 1):
        if over:
            if action["status"] != "not_armed":
                raise Refusal(f"action {number}: armed after a wait that did not match")
        elif action["armed_request"] is not None and action["armed_request"] < start:
            raise Refusal(f"action {number}: armed before the wait before it was over")
        elif action["kind"] == "wait":
            if action["status"] == "matched":
                start = action["last_request"] + 1
            else:
                over = True
    statuses = [action["status"] for action in actions]
    waits = [action["status"] for action in actions if action["kind"] == "wait"]
    if status in ("completed", "mark_missed"):
        # The route reached its end: past every wait, and an armed mark is missed.
        agree = (all(wait == "matched" for wait in waits) and "pending" not in statuses
                 and ("missed" in statuses) == (status == "mark_missed"))
    elif status == "halted":
        # A halt is reported whatever the route had reached.
        agree = True
    else:
        # A wait that times out stops the route, and nothing else times one out.
        agree = ("timed_out" in statuses) == (status == "wait_timed_out")
    if not agree:
        raise Refusal("the route status disagrees with its actions")


def timeline(report):
    """Check one-based row numbers, outcomes and advancing guest ticks."""
    rows = report.get("fields")
    budget = unsigned(report.get("requested_fields"), U32, "field budget")
    # A route can end before its request budget.
    if not isinstance(rows, list) or not 0 < len(rows) <= budget:
        raise Refusal("invalid field count")
    previous = -1
    for index, row in enumerate(rows, 1):
        if (not isinstance(row, dict) or type(row.get("index")) is not int
                or row["index"] != index or row.get("outcome") not in ("field", "no_field")):
            raise Refusal("missing or invalid request")
        ticks = unsigned(row.get("ticks"), U64, "guest ticks")
        if ticks <= previous:
            raise Refusal("guest ticks must advance")
        previous = ticks
    return rows


def measurement(report, *names):
    """Check a whole timeline and return the route and first request of each named match."""
    route = route_of(report)
    if route["status"] != "completed" or "halt" not in report or report["halt"] is not None:
        raise Refusal("need a completed route without a halt")
    rows = timeline(report)
    actions = {action["name"]: action for action in route["actions"]}

    def endpoint(name):
        action = actions.get(name)
        if action is None or action["status"] != "matched":
            raise Refusal("each named action must have matched")
        first, last = action["request"], action["last_request"]
        if first == action["armed_request"]:
            raise Refusal("an endpoint matched at arming")
        if last >= len(rows) or rows[first]["ticks"] != action["ticks"]:
            raise Refusal("a match disagrees with the recorded requests")
        for index in range(first, last + 1):
            scanout(rows[index])
        return first

    return route, [endpoint(name) for name in names]


def play_window(report, align, skip, fields):
    """Return the route and a half-open request range after the first matching picture."""
    unsigned(skip, U32, "skip")
    if not unsigned(fields, U32, "fields"):
        raise Refusal("need at least one field")
    route, (anchor,) = measurement(report, align)
    if (not isinstance(report.get("renderer"), str) or not report["renderer"]
            or type(report.get("expansion_pak")) is not bool
            or type(report.get("render_scale", 1)) is not int
            or report.get("render_scale", 1) not in (1, 2)
            or type(report.get("buffered_eeprom", False)) is not bool):
        raise Refusal("invalid launch settings")
    start = anchor + 1 + skip
    stop = start + fields
    rows = report["fields"]
    if stop > len(rows):
        raise Refusal("not enough requests after alignment")
    for action in route["actions"]:
        if action["status"] == "matched":
            first, last = action["request"], action["last_request"]
            if last >= len(rows) or rows[first]["ticks"] != action["ticks"]:
                raise Refusal("a match disagrees with the recorded requests")
            scanout(rows[first])
            scanout(rows[last])
    if any(rows[i]["outcome"] != "field" for i in range(anchor + 1, stop)):
        raise Refusal("missing field between alignment and the end of the span")
    return route, start, stop


def scanout(row):
    image = row.get("scanout")
    if (row["outcome"] != "field" or not isinstance(image, dict)
            or image.get("capture_stage") != "renderer_scanout"
            or not matches(SHA256, image.get("rgb_sha256"))
            or any(type(image.get(side)) is not int or not 0 < image[side] <= 65535
                   for side in ("width", "height"))):
        raise Refusal("need each field's own RGB8 renderer scanout")
    return image


def setup_of(report):
    """What the run was started with, by member. Compared and never printed."""
    def parts(value, keys):
        return {key: value.get(key) for key in keys} if isinstance(value, dict) else value

    paks = report.get("paks")
    if isinstance(paks, list):
        paks = [parts(pak, ("kind", "initial_sha256", "rom_sha256", "initial_ram_sha256"))
                for pak in paks]
    return {
        "expansion_pak": report.get("expansion_pak"),
        "buffered_eeprom": report.get("buffered_eeprom", False),
        "render_scale": report.get("render_scale", 1),
        # Reported only when switched off. A wait compares the pictures.
        "vi_gamma_dither": report.get("vi_gamma_dither", True) is not False,
        "renderer": report.get("renderer"),
        "cheats": parts(report.get("cheats"), ("sha256",)),
        "patches": report.get("patches"),
        "save": parts(report.get("save"), ("kind", "bytes", "initial_sha256")),
        "paks": paks,
        "disk_drive": report.get("disk_drive"),
        "disk": parts(report.get("disk"), ("inserted",)),
        "mouse": report.get("mouse"),
        # Only whether these were attached is a setting. The rest is what happened.
        **{member: member in report
           for member in ("sd_card", "voice_unit", "snap_station", "is_viewer")},
    }


def action_of(action):
    if not isinstance(action, dict):
        raise Refusal("not an object")
    name, kind, status = (action.get(key) for key in ("name", "kind", "status"))
    if not matches(NAME, name):
        raise Refusal("invalid name")
    if not isinstance(kind, str) or kind not in ACTION_STATUSES:
        raise Refusal("unknown kind")
    if not isinstance(status, str) or status not in ACTION_STATUSES[kind]:
        raise Refusal("unknown status for its kind")
    if "armed_request" not in action:
        raise Refusal("no armed_request")
    armed = action["armed_request"]
    if armed is not None:
        unsigned(armed, U32, "armed_request")
    if (armed is None) != (status == "not_armed"):
        raise Refusal("armed_request disagrees with the status")
    # A match is reported whole: its first request, ticks, distance and last request.
    row = [key in action for key in ("request", "ticks", "distance", "last_request")]
    request = ticks = last = None
    if status == "matched":
        if not all(row):
            raise Refusal("matched without request, ticks, distance and last_request")
        request = unsigned(action["request"], U32, "request")
        ticks = unsigned(action["ticks"], U64, "ticks")
        unsigned(action["distance"], U32, "distance")
        if request < armed:
            raise Refusal("matched before it was armed")
        last = unsigned(action["last_request"], U32, "last_request")
        if last < request:
            raise Refusal("last_request is before request")
    elif any(row):
        raise Refusal("request, ticks, distance or last_request without a match")
    return {"name": name, "kind": kind, "status": status, "armed_request": armed,
            "request": request, "ticks": ticks, "last_request": last}


def inversions(measured):
    """Count the pairs that the reference has in one order and the candidate in the other.

    `measured` has `(reference request, candidate request, name)` in file
    order. Equal requests in either run are no inversion. Also return the
    first action in reference order that the candidate has before an
    earlier one, after the earlier action that the candidate has last.
    """
    ranks = {request: rank for rank, request in
             enumerate(sorted({candidate for _, candidate, _ in measured}), 1)}
    tree = [0] * (len(ranks) + 1)
    ordered = sorted(range(len(measured)), key=lambda index: (measured[index][0], index))
    count, placed, latest, pair, group = 0, 0, None, None, []
    for position, index in enumerate(ordered):
        reference, candidate, name = measured[index]
        # Those placed so far are earlier in the reference. Count the later candidates.
        at, earlier = ranks[candidate], 0
        while at:
            earlier += tree[at]
            at -= at & -at
        count += placed - earlier
        if pair is None and latest is not None and latest[0] > candidate:
            pair = {"reference_first": latest[1], "candidate_first": name}
        group.append((candidate, name))
        last = position + 1 == len(ordered)
        if last or measured[ordered[position + 1]][0] != reference:
            # Place a whole group of equal reference requests at once.
            for candidate, name in group:
                at = ranks[candidate]
                while at < len(tree):
                    tree[at] += 1
                    at += at & -at
                if latest is None or candidate > latest[0]:
                    latest = (candidate, name)
            placed += len(group)
            group = []
    return count, pair


def action_pairs(reference, candidate, same_actions=False):
    """Require the same image, grid, action list and (by default) route file."""
    for key, what in (("route", "route files"), ("program", "cartridge images"), ("grid", "grids")):
        if reference[key] != candidate[key] and not (key == "route" and same_actions):
            raise Refusal(f"the reports name different {what}")
    pairs = list(zip(reference["actions"], candidate["actions"]))
    names = [action["name"] for action in reference["actions"]]
    if names != [action["name"] for action in candidate["actions"]]:
        raise Refusal("the reports list different action names, or in a different order")
    if any(first["kind"] != second["kind"] for first, second in pairs):
        raise Refusal("an action has a different kind in each report")
    return pairs


def compare_timing(reference, candidate):
    """Compare the effective histories independently of the requests."""
    result = {"timing": "unknown"}
    if reference is not None:
        result["reference_timing"] = reference
    if candidate is not None:
        result["candidate_timing"] = candidate
    if reference is not None and candidate is not None:
        result["timing_requests_differ"] = reference["requested"] != candidate["requested"]
        if reference["effective"] and candidate["effective"]:
            same = reference["effective"] == candidate["effective"]
            result["timing"] = "same" if same else "different"
    return result


def compare(reference, candidate, align, window, same_actions=False, earlier=False):
    """Judge the candidate's actions against the reference's. Return the result.

    With `same_actions`, two route files are compared if they list the same
    actions, and the result says that the files differ. With `earlier`, an
    action may come any number of requests sooner, and a changed order
    fails.
    """
    files_differ = reference["route"] != candidate["route"]
    pairs = action_pairs(reference, candidate, same_actions)
    names = [action["name"] for action in reference["actions"]]
    both = [first["request"] is not None and second["request"] is not None
            for first, second in pairs]
    if align is None:
        # The earliest in the reference that both runs matched, the first in
        # the file of several, or past the end if there is none.
        common = [(first["request"], index) for index, (first, _) in enumerate(pairs) if both[index]]
        at = min(common)[1] if common else len(pairs)
    elif align in names:
        at = names.index(align)
    else:
        raise Refusal("--align: the route has no action of that name")
    aligned = at < len(pairs) and both[at]
    offset = base = None
    # With a name, what the reference matched before this request is left out.
    start = pairs[at][0]["request"] if align is not None else None
    if aligned:
        offset = pairs[at][1]["request"] - pairs[at][0]["request"]
        base = pairs[at][1]["ticks"] - pairs[at][0]["ticks"]

    rows = []
    for index, (first, second) in enumerate(pairs):
        difference = tick_difference = None
        if aligned and both[index]:
            difference = second["request"] - offset - first["request"]
            tick_difference = second["ticks"] - base - first["ticks"]
        if index == at:
            verdict = "aligned" if aligned else "alignment_unmatched"
        elif first["request"] is None:
            verdict = "reference_missing"
        elif start is not None and first["request"] < start:
            verdict = "not_judged"
        elif second["request"] is None:
            verdict = "not_reached"
        elif not aligned:
            verdict = "not_judged"
        elif earlier and difference < -window:
            verdict = "earlier"
        else:
            verdict = "within" if abs(difference) <= window else "outside"
        # Matched at the armed request: the picture was showing before the action looked.
        early = [role for role, run in (("reference", first), ("candidate", second))
                 if run["request"] is not None and run["request"] == run["armed_request"]]
        shown = ("status", "armed_request", "request", "ticks")
        rows.append({
            "name": first["name"], "kind": first["kind"],
            "reference": {key: first[key] for key in shown},
            "candidate": {key: second[key] for key in shown},
            "difference": difference, "tick_difference": tick_difference, "verdict": verdict,
            "at_arming": "both" if len(early) == 2 else early[0] if early else None,
        })

    judged = JUDGED + ("earlier",) if earlier else JUDGED
    counts = {verdict: sum(row["verdict"] == verdict for row in rows) for verdict in judged}
    # Of the actions whose requests the verdict uses.
    measured = [row for row in rows if row["verdict"] in MEASURED]
    swapped, pair = inversions([(row["reference"]["request"], row["candidate"]["request"],
                                 row["name"]) for row in measured])
    differing = [member for member, value in reference["setup"].items()
                 if value != candidate["setup"][member]]
    counts = {"judged": sum(counts.values()), **counts,
              "not_judged": sum(row["verdict"] == "not_judged" for row in rows),
              "at_arming": sum(row["at_arming"] is not None for row in measured),
              "order_inversions": swapped, "setup_differences": len(differing)}
    differences = [abs(row["difference"]) for row in rows
                   if row["verdict"] in ("within", "earlier", "outside")]

    failures = [reason for reason, failed in (
        ("reference_not_completed", reference["status"] != "completed"),
        (f"candidate_{candidate['status']}", candidate["status"] in STOPPED),
        ("alignment_unmatched", not aligned),
        # Its request is when it was armed there: no time to take an offset from.
        ("alignment_at_arming", at < len(pairs) and rows[at]["at_arming"] is not None),
        ("outside_window", counts["outside"]),
        ("order_changed", earlier and swapped),
        # Sooner than the window only because its picture was showing when it was armed.
        ("earlier_at_arming", any(row["verdict"] == "earlier" and
                                  row["at_arming"] in ("candidate", "both") for row in rows)),
        ("not_reached", counts["not_reached"]),
        ("reference_missing", counts["reference_missing"]),
        ("nothing_judged", aligned and not counts["judged"]),
    ) if failed]
    return {
        "format": FORMAT, "version": VERSION,
        "verdict": "fail" if failures else "pass", "failures": failures,
        "window": window, **({"earlier_allowed": True} if earlier else {}), "counts": counts,
        "largest_difference": max(differences, default=None),
        "reference_status": reference["status"], "candidate_status": candidate["status"],
        **compare_timing(reference["timing"], candidate["timing"]),
        # Only of two route files, which `same_actions` alone lets through.
        **({"route_files_differ": True} if files_differ else {}),
        "order_pair": pair, "setup_differences": differing,
        "program_sha256": reference["program"], "route_sha256": reference["route"],
        **({"candidate_route_sha256": candidate["route"]} if files_differ else {}),
        "grid": reference["grid"],
        "alignment": {"name": names[at] if at < len(pairs) else None,
                      "selected": "earliest_matched_in_both" if align is None else "named",
                      "offset": offset, "tick_offset": base},
        "actions": rows,
    }


PUBLIC = ("format", "version", "verdict", "failures", "window", "earlier_allowed", "counts",
          "largest_difference", "timing", "timing_requests_differ",
          "reference_status", "candidate_status", "route_files_differ")


def counts_line(result):
    """The one line without an action name or a digest."""
    counts, largest = result["counts"], result["largest_difference"]
    reasons = f" ({', '.join(result['failures'])})" if result["failures"] else ""
    return (f"Route comparison {result['verdict']}{reasons}: "
            f"reference {result['reference_status']}, candidate {result['candidate_status']}, "
            f"judged {counts['judged']}, within {counts['within']}, "
            f"{'earlier ' + str(counts['earlier']) + ', ' if 'earlier' in counts else ''}"
            f"outside {counts['outside']}, "
            f"not reached {counts['not_reached']}, reference missing {counts['reference_missing']}, "
            f"not judged {counts['not_judged']}, "
            f"largest difference {'none' if largest is None else largest}, "
            f"matched at arming {counts['at_arming']}, "
            f"order inversions {counts['order_inversions']}, "
            f"setup differences {counts['setup_differences']}, window {result['window']}"
            f", timing {result['timing']}"
            f"{', timing requests differ' if result.get('timing_requests_differ') else ''}"
            f"{', route files differ' if result.get('route_files_differ') else ''}")


def text(result):
    def signed(value):
        return "-" if value is None else f"{value:+d}"

    def seen(run):
        return run["status"] if run["request"] is None else str(run["request"])

    alignment = result["alignment"]
    lines = [f"Route SHA-256 {result['route_sha256']} grid {result['grid']}"]
    if result.get("route_files_differ"):
        lines.append(f"Candidate route SHA-256 {result['candidate_route_sha256']}: "
                     "the route files differ and list the same actions")
    lines.append(f"Program SHA-256 {result['program_sha256']}")
    chosen = "named" if alignment["selected"] == "named" else "earliest matched in both"
    if alignment["offset"] is not None:
        lines.append(f"Alignment {alignment['name']} ({chosen}) offset {alignment['offset']:+d} "
                     f"ticks {alignment['tick_offset']:+d}")
    elif alignment["name"] is not None:
        lines.append(f"Alignment {alignment['name']} ({chosen}) not matched in both")
    else:
        lines.append("Alignment none: no action matched in both")
    for side in ("reference", "candidate"):
        if timing := result.get(f"{side}_timing"):
            requested = timing["requested"]
            lines.append(f"{side.title()} requested {requested['name']} v{requested['version']}")
            for boundary in timing["effective"]:
                profile = boundary["profile"]
                lines.append(f"  {boundary['event']} at request {boundary['request']} "
                             f"tick {boundary['ticks']}: {profile['name']} v{profile['version']}")
    table = [("name", "kind", "reference", "candidate", "difference", "ticks", "verdict", "note")]
    table.extend((row["name"], row["kind"], seen(row["reference"]), seen(row["candidate"]),
                  signed(row["difference"]), signed(row["tick_difference"]), row["verdict"],
                  f"at_arming {row['at_arming']}" if row["at_arming"] else "")
                 for row in result["actions"])
    widths = [max(map(len, column)) for column in zip(*table)]
    lines.extend("  ".join(cell.ljust(width) for cell, width in zip(row, widths)).rstrip()
                 for row in table)
    pair = result["order_pair"]
    if pair is not None:
        judged = "judged" if result.get("earlier_allowed") else "not judged"
        lines.append(f"Order, {judged}: first, reference has {pair['reference_first']} before "
                     f"{pair['candidate_first']}, candidate has them the other way round")
    if result["setup_differences"]:
        lines.append(f"Setup differs, not judged: {', '.join(result['setup_differences'])}")
    lines.append(counts_line(result))
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("reference", type=Path, metavar="REFERENCE.json",
                        help="report of the run to compare against")
    parser.add_argument("candidate", type=Path, metavar="CANDIDATE.json",
                        help="report of the same route on the other machine")
    parser.add_argument("--align", metavar="NAME",
                        help="alignment action (default: the earliest that both runs matched)")
    parser.add_argument("--window", default="30", metavar="REQUESTS",
                        help="largest aligned difference that passes (default 30)")
    parser.add_argument("--same-actions", action="store_true",
                        help="also compare the reports of two route files that list the same "
                             "actions, such as a copy with idle requests added")
    parser.add_argument("--earlier", action="store_true",
                        help="let an action come any number of requests sooner, and fail a changed order")
    parser.add_argument("--json", action="store_true", help="print one JSON object")
    parser.add_argument("--counts-only", action="store_true",
                        help="print only the verdict and counts, without names or digests")
    args = parser.parse_args(argv)
    # One spelling: decimal digits with no sign and no leading zero.
    if not WINDOW.fullmatch(args.window) or int(args.window) > U32:
        parser.error("--window must be a decimal number from 0 to 4294967295")
    try:
        runs = []
        for role, path in (("reference", args.reference), ("candidate", args.candidate)):
            try:
                runs.append(route_of(load(path)))
            except Refusal as error:
                raise Refusal(f"{role} report: {error}") from None
        result = compare(*runs, args.align, int(args.window), args.same_actions, args.earlier)
    except Refusal as error:
        parser.error(str(error))
    except (MemoryError, RecursionError):
        parser.error("the reports are too large or too deep to compare")
    if args.counts_only:
        result = {key: result[key] for key in PUBLIC if key in result}
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        print(counts_line(result) if args.counts_only else text(result))
    return 0 if result["verdict"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
