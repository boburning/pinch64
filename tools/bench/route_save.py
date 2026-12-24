#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a cartridge save change in play and its effect on two cold Exact boots.

Read five v2 reports, never a game, save or route. Both script replays
stop at a predeclared action in the original run. Each cold boot gets
one replay's committed bytes and the same input. Only the later save
should reach the chosen progress mark.
"""
import hashlib
import json
from pathlib import Path
import runpy
import sys

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal = routes["Refusal"]
# Exact board sizes in pinch64-core/src/{cartridge,flash}.rs.
SIZES = {"eeprom": (512, 2048), "sram": (32768, 98304, 131072), "flashram": (131072,)}
# Route conflicts and attachments excluded by a resolved script's declared start.
EXCLUDED = ("state", "roundtrip", "pak_changes", "disk_changes", "memory_objective",
            "verify_trace", "movie", "movie_out", "is_viewer", "sd_card", "disk_drive",
            "disk", "snap_station")


def digest(value):
    return routes["matches"](routes["SHA256"], value)


def board(report):
    save = report.get("save")
    if (not isinstance(save, dict) or not isinstance(save.get("kind"), str)
            or type(save.get("bytes")) is not int
            or save["bytes"] not in SIZES.get(save["kind"], ())
            or not digest(save.get("initial_sha256")) or not digest(save.get("final_sha256"))
            or save.get("changed") is not (save["initial_sha256"] != save["final_sha256"])
            or type(save.get("busy")) is not bool or type(report.get("save_written")) is not bool):
        raise Refusal("invalid cartridge save record")
    return save


def setup(report):
    """Compare the action reader's launch settings except the carried bytes."""
    program = routes["program_of"](report)
    settings = routes["setup_of"](report)
    if (not isinstance(settings["renderer"], str) or not settings["renderer"]
            or type(settings["expansion_pak"]) is not bool
            or type(settings["buffered_eeprom"]) is not bool
            or type(settings["render_scale"]) is not int or settings["render_scale"] not in (1, 2)
            or report.get("halt", True) is not None or any(key in report for key in EXCLUDED)):
        raise Refusal("need an uninterrupted rendered boot compatible with the resolved script")
    if "voice_unit" in report:
        voice = report["voice_unit"]
        if (not isinstance(voice, dict) or voice.get("said") != []
                or type(voice.get("port")) is not int or not 2 <= voice["port"] <= 4):
            raise Refusal("invalid voice unit or extra input")
        settings["voice_unit"] = voice["port"]
    save = board(report)
    settings["save"] = (save["kind"], save["bytes"])
    settings["program"] = program
    return settings


def engine(report):
    execution = report.get("execution", {})
    rsp = report.get("rsp_blocks", {})
    if (not isinstance(execution, dict) or not isinstance(rsp, dict)
            or "rsp_blocks" in report and type(rsp.get("enabled")) is not bool):
        raise Refusal("invalid execution record")
    return (report.get("timing_contract"), execution.get("engine"), rsp.get("enabled"),
            report.get("host"), report.get("pinch64_version"), report.get("renderer_profile"))


def same(left, right):
    # Python equality alone equates true with 1 and 1.0. Ignore object order.
    return json.dumps(left, sort_keys=True) == json.dumps(right, sort_keys=True)


def replay(play, settings, report, script, request):
    """Bind a committed snapshot to a prefix ending at the first match."""
    if (not same(setup(report), settings) or not same(engine(report), engine(play))
            or report["save"]["initial_sha256"] != play["save"]["initial_sha256"]):
        raise Refusal("replay launch differs from the route")
    source = report.get("input")
    if (not isinstance(source, dict) or source.get("source") != "script"
            or source.get("script_sha256") != script or "route" in report):
        raise Refusal("replay did not use the resolved script")
    rows = routes["timeline"](report)
    if len(rows) != request + 1 or report["requested_fields"] != len(rows):
        raise Refusal("replay must end on the selected request")
    if any(not same(row, original) for row, original in zip(rows, play["fields"])):
        raise Refusal("replay observations differ from the route")
    if not report["save_written"] or report["save"]["busy"]:
        raise Refusal("need a completed save export at each boundary")
    if len(rows) == len(play["fields"]):
        if (report["save"] != play["save"] or not digest(play.get("state_digest"))
                or report.get("state_digest") != play["state_digest"]):
            raise Refusal("full replay disagrees with the final save or state")
    return report["save"]["final_sha256"]


def snapshots(reports, start, end):
    play = next(reports)
    settings = setup(play)
    _, (first, last) = routes["measurement"](play, start, end)
    if first >= last:
        raise Refusal("the start must match before the end")
    script = play["route"].get("script_out")
    if (not isinstance(script, dict) or script.get("written") is not True
            or type(script.get("requests")) is not int or script["requests"] != len(play["fields"])
            or not digest(script.get("sha256"))):
        raise Refusal("need the route's complete resolved script")
    before = replay(play, settings, next(reports), script["sha256"], first)
    after = replay(play, settings, next(reports), script["sha256"], last)
    return settings, play["save"]["initial_sha256"], before, after


def boot(settings, report, mounted, resume):
    route = routes["route_of"](report)
    if not same(setup(report), settings) or report["save"]["initial_sha256"] != mounted:
        raise Refusal("cold boot used a different image, setup or starting save")
    if "timing_contract" in report and report["timing_contract"] != "exact":
        raise Refusal("cold boot timing is not Exact")
    if not digest(report.get("input_sha256")):
        raise Refusal("record both boots with --input-digest")
    rows = routes["timeline"](report)
    actions = route["actions"]
    if (len(actions) != 1 or actions[0]["kind"] != "mark" or actions[0]["name"] != resume
            or actions[0]["status"] not in ("matched", "missed")
            or route["status"] not in ("completed", "mark_missed")):
        raise Refusal("need a finished route with just the progress mark")
    mark = report["route"]["actions"][0]
    armed = mark["armed_request"]
    if armed >= len(rows):
        raise Refusal("progress mark armed outside the run")
    # A missed mark needs actual pictures over the same observation window.
    best = mark.get("best")
    if not isinstance(best, dict):
        raise Refusal("no observed progress comparison")
    nearest = routes["unsigned"](best.get("request"), routes["U32"], "best request")
    distance = routes["unsigned"](best.get("distance"), 25_500, "best distance")
    if not armed <= nearest < len(rows):
        raise Refusal("best comparison outside the observation window")
    pictures = []
    for row in rows[armed:]:
        image = routes["scanout"](row)
        pictures.append((image["width"], image["height"], image["rgb_sha256"]))
    if mark["status"] == "matched":
        routes["measurement"](report, resume)
        matched = mark["distance"]
        if (nearest > mark["last_request"] or not distance <= matched <= 25_500
                or nearest == mark["request"] and distance != matched
                or nearest > mark["request"] and distance == matched
                or mark["last_request"] == mark["request"] and nearest != mark["request"]):
            raise Refusal("best comparison disagrees with the match")
    return route, mark, pictures


def check_hold(left, right, old, new):
    """Refuse a miss or a late match contradicted by the pictures we know."""
    armed = new["armed_request"]
    first = new["request"] - armed
    stop = new["last_request"] - armed + 1
    # The control observed at least through the reload's hold and its
    # own best comparison. Later pictures could be past the mark's max.
    observed = max(stop, old["best"]["request"] - armed + 1)
    # The first match and the two best comparisons have known distances.
    # Equal RGB images on the same grid must have the same distance.
    distances = {right[first]: new["distance"]}
    for pictures, best in ((left, old["best"]), (right, new["best"])):
        picture = pictures[best["request"] - armed]
        if distances.setdefault(picture, best["distance"]) != best["distance"]:
            raise Refusal("identical pictures have conflicting distances")

    qualifying = set(right[first:stop])
    qualifying.add(right[new["best"]["request"] - armed])
    # A picture at least as close as the first match must also qualify.
    # So must the control's best if any known hit appeared on the control.
    if (old["best"]["distance"] <= new["distance"]
            or any(image in qualifying for image in left[:observed])):
        qualifying.add(left[old["best"]["request"] - armed])

    for pictures, limit, best in ((left, observed, old["best"]), (right, stop, new["best"])):
        held = 0
        closest = (best["distance"], best["request"])
        for i, picture in enumerate(pictures[:limit]):
            if picture in distances and (distances[picture], i + armed) < closest:
                raise Refusal("a better or earlier identical picture contradicts the best comparison")
            held = held + 1 if picture in qualifying else 0
            if held == stop - first and (pictures is left or i + 1 < stop):
                raise Refusal("identical qualifying pictures contradict the reported hold")


def compare(reports, start, end, resume):
    # Read the route with one replay at a time, then just the two cold boots.
    reports = iter(reports)
    settings, initial, before, earned = snapshots(reports, start, end)
    control, reload = reports
    baseline, old, left = boot(settings, control, before, resume)
    restored, new, right = boot(settings, reload, earned, resume)
    routes["action_pairs"](baseline, restored)
    if (not same(engine(control), engine(reload)) or len(left) != len(right)
            or old["armed_request"] != new["armed_request"]
            or control["input_sha256"] != reload["input_sha256"]):
        raise Refusal("cold boots differ in engine, span, arming or controller input")

    erased = hashlib.sha256(b"\xff" * settings["save"][1]).hexdigest()
    failures = []
    if before == earned:
        failures.append("unchanged")
    if initial == earned:
        failures.append("same_as_boot")
    if earned == erased:
        failures.append("erased")
    if old["status"] == "matched":
        failures.append("control_matched")
    if new["status"] != "matched":
        failures.append("reload_missed")
    if not failures:
        check_hold(left, right, old, new)
    return {"format": "pinch64-route-save", "version": 1,
            "verdict": "fail" if failures else "pass", "failures": failures}


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    for name in ("start", "end", "resume"):
        parser.add_argument("--" + name, required=True, metavar="NAME")
    roles = ("play", "before", "after", "control", "reload")
    for role in roles:
        parser.add_argument(role, type=Path, metavar=role.upper() + ".json")
    args = parser.parse_args()
    try:
        reports = (routes["load"](getattr(args, role)) for role in roles)
        result = compare(reports, args.start, args.end, args.resume)
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except (MemoryError, RecursionError):
        parser.exit(2, "reports too large or too deep\n")
    print(json.dumps(result, indent=2))
    return 0 if result["verdict"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
