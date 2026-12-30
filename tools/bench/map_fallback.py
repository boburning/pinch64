# SPDX-License-Identifier: GPL-3.0-or-later
"""Private, partial map evidence from a prepared Fast v4 cartridge run.

Use only through map_build.py. The separate stdout of a trusted run is
the authority for the file, runtime and guest interval. Recreate its map
and plan locally. Never treat a fallback subset as a whole route.
"""
from collections import Counter
import hashlib
from pathlib import Path
import runpy

TOOLS = Path(__file__).resolve().parents[2] / "research" / "pinch64-hybrid" / "tools"
native = runpy.run_path(str(TOOLS / "native_plan.py"))
trial = runpy.run_path(str(TOOLS / "native_trial.py"))
share = native["share"]
routes = share["routes"]
Refusal, unsigned, U64 = share["Refusal"], share["unsigned"], share["U64"]
same, CONTRACT = trial["same"], trial["CONTRACT"]
PATHS = ("interpreted", "stepped_inside", "stepped_outside")
OMISSIONS = ("unrepresentable", "unknown", "dropped")
LIMIT = 262_144
RECORD_BYTES = 32 * 1024 * 1024


def sha(data):
    return hashlib.sha256(data).hexdigest()


def artifacts(text, image, derived, cartridge):
    """Reproduce the inputs of native_plan.py and the exact plan it writes."""
    data = text.encode()
    sections = share["map_of"](data)
    lines, counts = native["plan"](sections, image)
    plan = "".join(line + "\n" for line in lines).encode("ascii")
    if not plan or max(len(plan), len(data)) > routes["LIMIT"] or counts["outside_image"]:
        raise Refusal("cannot reproduce a bounded native plan")
    return sections, {
        "rom_sha256": cartridge, "derived_image_sha256": sha(image) if derived else None,
        "map_sha256": sha(data), "plan_sha256": sha(plan),
    }


def interval(run, cartridge):
    """Check the live report before using its fields to identify the interval."""
    report = run["report"]
    fields = report["fields"]
    if not 1 <= len(fields) <= share["U32"]:
        raise Refusal("missing field requests")
    trial["check_live"](run, len(fields))
    if report["rom_sha256"] != cartridge or not routes["matches"](
            routes["SHA256"], report["state_digest"]):
        raise Refusal("wrong cartridge or missing final state")
    takeover = unsigned(report["takeover_ticks"], U64, "takeover")
    ticks, retired, faults, events = takeover, 0, 0, 0
    for stop in fields:
        at = stop["at"]
        if set(stop) != {"ticks", "event_tick", "at"} or set(at) != {"retired", "faults"}:
            raise Refusal("invalid field stop")
        now = unsigned(stop["ticks"], U64, "stop time")
        if now < ticks or at["retired"] < retired or at["faults"] < faults:
            raise Refusal("field stops out of order")
        ticks, retired, faults = now, at["retired"], at["faults"]
        if stop["event_tick"] is not None:
            if unsigned(stop["event_tick"], U64, "event time") > ticks:
                raise Refusal("event after field stop")
            events += 1
    if not same(ticks, report["cpu"]["time"]):
        raise Refusal("wrong final time")
    parts = run["share"]
    if (set(parts) != {*PATHS, "compiled", "by_word"}
            or sum(unsigned(parts[k], U64, "a share") for k in (*PATHS, "compiled")) != retired
            or unsigned(parts["by_word"], U64, "by-word count") > parts["compiled"]):
        raise Refusal("inconsistent CPU share")
    return {"takeover_ticks": takeover, "requests": len(fields), "events": events,
            "last": fields[-1], "state_digest": report["state_digest"]}


def counts(row):
    if not isinstance(row, list) or len(row) != len(PATHS):
        raise Refusal("expected three fallback counts")
    return {key: unsigned(n, U64, "fallback count") for key, n in zip(PATHS, row)}


def observation(raw, run, expected):
    """Bind the raw bytes to the receipt, then reconcile every retirement."""
    receipt = run["fallback"]
    if set(receipt) != {"sha256", "inputs", "pairs", "observations_complete"}:
        raise Refusal("invalid fallback receipt")
    if sha(raw) != receipt["sha256"]:
        raise Refusal("fallback file differs from the run receipt")
    data = routes["parse"](raw)
    runtime = receipt["inputs"]["runtime_sha256"]
    if not routes["matches"](routes["SHA256"], runtime):
        raise Refusal("missing runtime identity")
    inputs = expected | {"runtime_sha256": runtime}
    if receipt["inputs"] != inputs or data["inputs"] != inputs:
        raise Refusal("cannot reproduce the fallback inputs")
    required = {
        "format": "pinch64-native-fallback", "version": 1, **CONTRACT,
        "interval": interval(run, expected["rom_sha256"]), "share": run["share"],
        "call_targets": [],
    }
    if (set(data) != {*required, "inputs", "limit", "observations_complete", "words",
                     "idle_ticks", "idle_budget", *OMISSIONS}
            or not same({k: data[k] for k in required}, required)):
        raise Refusal("wrong fallback format, timing, interval, share or calls")
    duration = data["interval"]["last"]["ticks"] - data["interval"]["takeover_ticks"]
    if not (unsigned(data["idle_budget"], U64, "idle budget")
            <= unsigned(data["idle_ticks"], U64, "idle time") <= duration):
        raise Refusal("inconsistent idle time")
    limit = unsigned(data["limit"], LIMIT, "pair limit")
    words = share["pairs"](data["words"], 5, "fallback words")
    if not limit or len(words) > limit:
        raise Refusal("inconsistent fallback pair limit")
    totals = Counter()
    for _, _, *row in words:
        path = counts(row)
        if not any(path.values()):
            raise Refusal("a fallback word has no retirements")
        totals.update(path)
    missing = Counter()
    for name in OMISSIONS:
        missing.update(counts(data[name]))
    if any(data["dropped"]) and len(words) != limit:
        raise Refusal("dropped retirements below the pair limit")
    complete = not any(missing.values())
    if (not same(receipt["pairs"], len(words)) or receipt["observations_complete"] is not complete
            or data["observations_complete"] is not complete
            or any(totals[k] + missing[k] != run["share"][k] for k in PATHS)):
        raise Refusal("fallback counts do not reconcile with the run")
    return data


def read(files, expected):
    words, report = files
    raw = routes["read_bytes"](words, RECORD_BYTES)
    run = routes["load"](report)
    try:
        return observation(raw, run, expected)
    except Refusal:
        raise
    except (KeyError, ValueError, TypeError, IndexError, OverflowError):
        raise Refusal("invalid fallback record or run report") from None


def membership(pc, word, active, sections, image):
    """Match at this PC across overlays, without guessing why execution fell back."""
    result = "new_variant" if active else "unmapped"
    for first, end, index, _ in active:
        section = sections[index]
        delta, relocs = section["delta"], section["relocs"]
        if delta is None or first + delta < 0 or end + delta > len(image):
            if result != "mapped_unbuilt":
                result = "unresolved"
            continue
        offset = pc + delta
        stored = int.from_bytes(image[offset:offset + 4], "big")
        kind = relocs.get(pc)
        if kind == "R_MIPS_32":
            # The plan leaves every bit open. It cannot prove a new variant.
            if result != "mapped_unbuilt":
                result = "unresolved"
        elif share["agreement"](stored, word, kind) in (share["EXACT"], share["MASKED"]):
            # The compiler skips the entire function if any of it is in KSEG1,
            # if it crosses into or out of KSEG0, or if it ends KUSEG.
            if (end < 0x8000_0000 or 0x8000_0000 <= first and end <= 0xA000_0000
                    or 0xC000_0000 <= first):
                return "mapped_built"
            result = "mapped_unbuilt"
    return result


def selection(data, sections, image):
    groups = {k: Counter(dict.fromkeys(PATHS, 0)) for k in (
        "mapped_built", "mapped_unbuilt", "unresolved", "unmapped", "new_variant")}
    selected = []
    for (pc, word, *row), spans in share["covering"](data["words"], share["spans_of"](sections)):
        key = membership(pc, word, spans, sections, image)
        groups[key].update(dict(zip(PATHS, row)))
        if key in {"unmapped", "new_variant"}:
            selected.append([pc, word, sum(row)])
    partial = not data["observations_complete"] or any(groups["unresolved"].values())
    if partial and not selected:
        raise Refusal("incomplete fallback with no eligible observations")
    report = {
        "partial": partial, "pairs": len(data["words"]), "selected_pairs": len(selected),
        "paths": groups | {k: counts(data[k]) for k in OMISSIONS},
        "idle_ticks": data["idle_ticks"], "idle_budget": data["idle_budget"],
        "faults": data["interval"]["last"]["at"]["faults"],
    }
    if not selected:
        return None, report
    # Only the builder sees this subset. No proof of a call, no idle work.
    value = {
        "format": "pinch64-retire-record", "version": 2,
        "cartridge_sha256": data["inputs"]["rom_sha256"],
        "from_request": 0, "requests": data["interval"]["requests"],
        "instructions": selected, "retired": sum(row[2] for row in selected),
        "call_targets": [], "idle": [], "idle_skipped": 0,
    }
    share["record_of"](value)
    return value, report


def change(record, before, after, image):
    """Score the same ordered pairs twice, with each route's own call targets."""
    def credit(sections):
        _, _, rows = share["score"](record, sections, image, split_inside=True)
        return [reason for _, _, reason in rows]

    old, new = credit(before), credit(after)
    result = {k: {"exact": 0, "masked": 0} for k in ("before", "after", "gained", "lost")}
    for (_, _, n), a, b in zip(record["instructions"], old, new, strict=True):
        if a in result["before"]:
            result["before"][a] += n
            if a != b:
                result["lost"][a] += n
        if b in result["after"]:
            result["after"][b] += n
            if a != b:
                result["gained"][b] += n
    return {"retired": sum(row[2] for row in record["instructions"]), **result}


def rebuild(build, values, image, pairs, holdout, *, derived, swept, check):
    """Replay the original recipe and any preceding expansions in order."""
    options = {"derived": derived, "swept": swept, "check": check}
    original = [share["record_of"](value) for value in values]
    cartridge = original[0]["cartridge"]
    fixed = None
    if holdout is not None:
        fixed = share["record_of"](routes["load"](holdout))
        if fixed["cartridge"] != cartridge:
            raise Refusal("the holdout names another cartridge")
    text, summary = build(values, image, **options)
    initial, expected = artifacts(text, image, derived, cartridge)
    sections = initial
    steps, runtime = [], None
    for files in pairs:
        data = read(files, expected)
        if runtime is not None and runtime != data["inputs"]["runtime_sha256"]:
            raise Refusal("fallback records from different runtimes")
        runtime = data["inputs"]["runtime_sha256"]
        selected, step = selection(data, sections, image)
        before = sections
        if selected is not None:
            values = [*values, selected]
            text, summary = build(values, image, **options)
            sections, expected = artifacts(text, image, derived, cartridge)
        observed = {"instructions": [(pc, word, sum(row)) for pc, word, *row in data["words"]],
                    "target_pairs": set()}
        step["observed"] = change(observed, before, sections, image)
        steps.append(step)
    summary["fallback"] = {
        "contract": CONTRACT, "steps": steps,
        "retire_record_timing": "unspecified",
        "original": [change(record, initial, sections, image) for record in original],
        "holdout": change(fixed, initial, sections, image) if fixed else None,
    }
    return text, summary
