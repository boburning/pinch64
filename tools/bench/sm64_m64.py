#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the opening or castle approach from one archived SM64 recording.

Use --run for read-driven playback. The separate --seed experiment requires
the neutral schedule to reproduce exactly. Inspect the actual final scenes.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import struct
import subprocess
import time


check_poll = runpy.run_path(str(Path(__file__).with_name("sweep.py")))["check_poll"]
MOVIE = "8459b00348dedf80d0dab4181f79eb0c8507dd1256da389390b919bf66046555"
GAME = "17ce077343c6133f8c9f2d6d6d9a4ab62c8cd2aa57c40aea1f490b4c8bb21d91"
REQUESTS = 1280
LIMIT = 2048
START = 117  # Zero-based sample, not a VI or a Pinch64 request.
STICK = 1611
CASTLE_REQUESTS = 3840
CASTLE_READS = 1774
STICK_REQUEST = 3514
CHANGED_SCANOUT = 3584
NEUTRAL = bytes(4)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read(path, limit):
    if not path.is_file():
        raise ValueError("expected a regular file")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    if len(data) > limit:
        raise ValueError("input exceeds size limit")
    return data


def opening(path):
    # The whole-file pin fixes the v3 header, power-on, one controller,
    # no Pak, and TAS Input Plugin 0.6. Never interpret the untested tail.
    data = read(path, 562892)
    if len(data) != 562892 or digest(data) != MOVIE:
        raise ValueError("expected the pinned US 120-star movie")
    prefix = data[1024:1024 + 4 * LIMIT]
    return [prefix[i:i + 4] for i in range(0, len(prefix), 4)]


def observations(report):
    """Return all observable port-one replies, grouped by request."""
    save, fields = report.get("save"), report.get("fields")
    count = report.get("requested_fields")
    if (report.get("format") != "pinch64-cartridge-run" or report.get("version") != 2
            or report.get("cartridge_sha256") != GAME
            or type(report.get("expansion_pak")) is not bool
            or not isinstance(report.get("renderer"), str) or not report["renderer"]
            or any(k in report for k in ("paks", "sd_card", "roundtrip", "buffered_eeprom", "is_viewer"))
            or not isinstance(save, dict) or save.get("kind") != "eeprom"
            or save.get("bytes") != 512 or save.get("initial_sha256") != digest(b"\xff" * 512)):
        raise ValueError("expected rendered US SM64 cold boot with erased EEPROM and no accessories")
    if (report.get("halt", True) is not None or type(count) is not int or not 1 <= count <= 8192
            or not isinstance(fields, list) or len(fields) != count):
        raise ValueError("incomplete or oversized run")

    result = []
    previous = 0
    for i, field in enumerate(fields):
        if (not isinstance(field, dict) or type(field.get("index")) is not int
                or field["index"] != i + 1 or field.get("outcome") not in ("field", "no_field")
                or type(field.get("ticks")) is not int or field["ticks"] < previous):
            raise ValueError(f"request {i}: missing or invalid field record")
        ports = field.get("polls")
        if not isinstance(ports, list) or ports[1:] != [None] * 3:
            raise ValueError(f"request {i}: expected controller polls on port 1 only")
        poll = ports[0]
        replies = []
        if poll is not None:
            try:
                check_poll(poll, previous, field["ticks"])
            except ValueError as error:
                raise ValueError(f"request {i}: {error}") from error
            if poll.get("count") not in (1, 2):
                raise ValueError(f"request {i}: need explicit count and every reply")
            for reply in ([poll["first"], poll] if "first" in poll else [poll]):
                if len(reply["bytes"]) != 4:
                    raise ValueError(f"request {i}: partial reply")
                replies.append((reply["guest_ticks"], bytes(reply["bytes"])))
        result.append(replies)
        previous = field["ticks"]
    return result


def project(samples, counts):
    """Offer the next sample until consumed. Never skip or split a press."""
    cursor, states, control = 0, [], []
    for i, count in enumerate(counts):
        if cursor + max(1, count) > len(samples):
            raise ValueError(f"request {i}: opening exhausted")
        state = samples[cursor]
        if count == 2 and samples[cursor + 1] != state:
            raise ValueError(f"request {i}: distinct samples {cursor} and {cursor + 1}")
        states.append(state)
        control.append(NEUTRAL if cursor == START else state)
        if cursor == START and count:
            start_request = i
        cursor += count
    if cursor <= START:
        raise ValueError("no sampled Start in this window")
    return states, control, start_request


def script(states, expansion):
    lines = [f"program {GAME}", "start boot" + (" expansion-pak" if expansion else "")]
    previous = NEUTRAL
    for i, state in enumerate(states):
        if state != previous:
            buttons, x, y = struct.unpack(">Hbb", state)
            lines.append(f"{i} 0x{buttons:04x} {x} {y}")
            previous = state
    return ("\n".join([*lines, f"end {len(states)}", ""])).encode("ascii")


def check_inputs(report, replies, states, source):
    if report.get("input") != source or len(replies) != len(states):
        raise ValueError("unexpected script or request count")
    offered = b"".join(b"\x01" + state + bytes(15) for state in states)
    if report.get("input_sha256") != digest(offered):
        raise ValueError("offered input digest mismatch")
    for i, group in enumerate(replies):
        for _, data in group:
            if data != states[i]:
                raise ValueError(f"request {i}: controller reply mismatch")


def load_run(path):
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError("ambiguous duplicate report key")
        return obj

    report = json.loads(read(path, 16 * 1024 * 1024), object_pairs_hook=unique)
    if not isinstance(report, dict):
        raise ValueError("expected a headless report")
    return report, observations(report)


def poll_script(samples):
    return b"poll-input-v1\n" + script(samples, False)


def control_samples(samples, castle):
    control = samples.copy()
    if castle:
        for i in range(STICK, len(control)):
            control[i] = samples[i][:2] + bytes(2)
    else:
        control[START] = NEUTRAL
    return control


def delivered(report, replies, samples):
    """Compare each received word against the archive, independent of host offers."""
    raw = bytearray()
    offered = []
    positions = {}
    last = -1
    for i, group in enumerate(replies):
        cursor = len(raw) // 4
        if cursor >= len(samples):
            raise ValueError(f"request {i}: exhausted at sample {cursor}")
        offered.append(samples[cursor])
        for tick, data in group:
            n = len(raw) // 4
            if tick <= last:
                raise ValueError(f"request {i}: ambiguous tick at sample {n}")
            if n >= len(samples) or data != samples[n]:
                raise ValueError(f"request {i}: missing or different sample {n}")
            if n == START:
                positions["start_request"] = i
            if n == STICK:
                positions["stick_request"] = i
            raw.extend(data)
            last = tick
    consumed = len(raw) // 4
    if consumed <= 135:
        raise ValueError(f"only {consumed} reads, need Start and A")
    source = dict(source="poll_script", script_sha256=digest(poll_script(samples)),
                  consumed=consumed, error=None)
    if not isinstance(report.get("input"), dict) or type(report["input"].get("consumed")) is not int:
        raise ValueError("missing sample position")
    if report["input"]["consumed"] != consumed:
        raise ValueError(f"expected final sample position {consumed}")
    check_inputs(report, replies, offered, source)
    return dict(samples=consumed, received_sha256=digest(raw), script_sha256=source["script_sha256"],
                counts_sha256=digest(bytes(map(len, replies))), **positions)


def renderer_scanout(field, where):
    shot = field.get("scanout")
    if (field["outcome"] != "field" or not isinstance(shot, dict)
            or shot.get("capture_stage") != "renderer_scanout"
            or not isinstance(shot.get("rgb_sha256"), str)
            or not re.fullmatch("[0-9a-f]{64}", shot["rgb_sha256"])):
        raise ValueError(f"missing {where} renderer scanout")
    width, height = shot.get("width"), shot.get("height")
    if any(type(v) is not int or v <= 0 for v in (width, height)):
        raise ValueError(f"empty {where} scanout")
    return shot


def final_image(report, path):
    if report.get("scanout_written") is not True:
        raise ValueError("missing final scanout file")
    shot = renderer_scanout(report["fields"][-1], "final")
    width, height = shot["width"], shot["height"]
    ppm = read(path, 16 * 1024 * 1024)
    header = f"P6\n{width} {height}\n255\n".encode("ascii")
    rgb = ppm[len(header):]
    if (not ppm.startswith(header) or len(rgb) != 3 * width * height
            or digest(rgb) != shot.get("rgb_sha256")):
        raise ValueError("image differs from final scanout")
    return shot["rgb_sha256"]


def compare_fields(a, b, length):
    if a["renderer"] != b["renderer"]:
        raise ValueError("different renderer")
    for i in range(length):
        x, y = a["fields"][i], b["fields"][i]
        if x != y:
            keys = sorted(k for k in x.keys() | y.keys() if k not in x or k not in y or x[k] != y[k])
            raise ValueError(f"request {i}: changed {', '.join(keys)}")


def check_control(positive, control, changed, castle=False):
    compare_fields(positive, control, changed)
    a, b = (r["fields"][changed]["polls"][0] for r in (positive, control))
    if (not a or not b or a["count"] != 1 or b["count"] != 1
            or a["guest_ticks"] != b["guest_ticks"] or a["bytes"] == b["bytes"]):
        raise ValueError(f"request {changed}: need matched timing and different replies")
    if castle:
        # After the stick changes, compare just the onset of the visual change.
        for i in range(changed, CHANGED_SCANOUT + 1):
            x, y = (renderer_scanout(r["fields"][i], f"request {i}") for r in (positive, control))
            if i < CHANGED_SCANOUT and x != y:
                raise ValueError(f"request {i}: scanout changed before {CHANGED_SCANOUT}")
            if i == CHANGED_SCANOUT and x["rgb_sha256"] == y["rgb_sha256"]:
                raise ValueError(f"request {i}: expected a changed scanout")
    a, b = (r["fields"][-1]["scanout"] for r in (positive, control))
    if a["rgb_sha256"] == b["rgb_sha256"]:
        raise ValueError("identical final scanouts, inconclusive control")


def run_route(paths, samples, baseline, castle):
    exe, rom, dest = (p.resolve() for p in paths)
    if digest(read(rom, 8388608)) != GAME:
        raise ValueError("expected the exact US image, big-endian DAT 0717")
    private_directory(dest)
    requests = CASTLE_REQUESTS if castle else REQUESTS
    timeout = 480 if castle else 240
    sequences = {"positive": samples, "control": control_samples(samples, castle)}
    for name, sequence in sequences.items():
        content = poll_script(sequence)
        if baseline and read(baseline / f"{name}.poll", 65536) != content:
            raise ValueError(f"{name}: changed frozen inputs")
        (dest / f"{name}.poll").write_bytes(content)

    summary, originals = {}, {}
    runs = [("positive", "positive"), ("control", "control"), ("repeat", "positive")]
    if castle:
        runs.append(("control-repeat", "control"))
    for label, name in runs:
        image = dest / f"{label}.ppm"
        path = dest / f"{label}.json"
        command = [exe, "cartridge", "run", "--render", "--fields", str(requests),
                   "--format", "json", "--poll-input", dest / f"{name}.poll", "--scanout", image, rom]
        start = time.monotonic()
        with path.open("xb") as out, (dest / f"{label}.log").open("xb") as err:
            try:
                status = subprocess.run(command, stdout=out, stderr=err, timeout=timeout).returncode
            except subprocess.TimeoutExpired:
                raise ValueError(f"{label}: exceeded {timeout} seconds") from None
        elapsed = time.monotonic() - start
        if status:
            raise ValueError(f"{label}: exit {status}, inspect {label}.log and JSON")
        report, replies = load_run(path)
        if report["expansion_pak"] or len(replies) != requests:
            raise ValueError(f"{label}: changed boot or request count")
        if baseline:
            frozen, prior = load_run(baseline / f"{name}.json")
            if frozen["expansion_pak"] or len(prior) != requests:
                raise ValueError(f"{label}: changed baseline boot or request count")
            compare_fields(frozen, report, requests)
            if (frozen.get("input") != report.get("input")
                    or frozen.get("input_sha256") != report.get("input_sha256")):
                raise ValueError(f"{label}: changed baseline input")
        result = delivered(report, replies, sequences[name])
        if castle:
            if result.get("stick_request") != STICK_REQUEST:
                raise ValueError(f"{label}: expected sample {STICK} at request {STICK_REQUEST}, "
                                 f"observed {result.get('stick_request')}")
            if result["samples"] != CASTLE_READS:
                raise ValueError(f"{label}: expected {CASTLE_READS} reads, observed {result['samples']}")
        result["seconds"] = round(elapsed, 3)
        result["rgb_sha256"] = final_image(report, image)
        summary[label] = result
        if name in originals:
            compare_fields(originals[name], report, requests)
        elif name == "control":
            changed = STICK_REQUEST if castle else summary["positive"]["start_request"]
            check_control(originals["positive"], report, changed, castle)
        originals.setdefault(name, report)
    return summary


def private_directory(dest):
    if dest.is_relative_to(Path(__file__).resolve().parents[2]):
        raise ValueError("keep inputs and results outside the checkout")
    dest.mkdir(mode=0o700)


def probe(args):
    samples = opening(args.movie)
    summary = dict(movie_sha256=MOVIE, prefix_sha256=digest(b"".join(samples)),
                   sample_limit=LIMIT, start_sample=START, result="source_only")
    if args.run:
        summary.update(requests=CASTLE_REQUESTS if args.castle else REQUESTS,
                       runs=run_route(args.run, samples, args.baseline, args.castle),
                       result="inspect_scenes_privately")
        if args.castle:
            summary.update(stick_sample=STICK, first_changed_scanout=CHANGED_SCANOUT)
        return summary
    if not args.seed:
        return summary

    seed, neutral = load_run(args.seed)
    check_inputs(seed, neutral, [NEUTRAL] * len(neutral), {"source": "default"})
    counts = list(map(len, neutral))
    states, control, start = project(samples, counts)
    expansion = seed["expansion_pak"]
    positive, negative = script(states, expansion), script(control, expansion)
    summary.update(requests=len(counts), samples=sum(counts), start_request=start,
                   counts_sha256=digest(bytes(counts)), script_sha256=digest(positive),
                   control_sha256=digest(negative), result="proposed")
    if args.write:
        dest = args.write.resolve()
        private_directory(dest)
        (dest / "opening.txt").write_bytes(positive)
        (dest / "without-start.txt").write_bytes(negative)
        return summary

    def check_run(path, inputs, content):
        report, replies = load_run(path)
        if report["expansion_pak"] != expansion:
            raise ValueError("changed memory size")
        check_inputs(report, replies, inputs, {"source": "script", "script_sha256": digest(content)})
        return replies

    actual = check_run(args.replay, states, positive)
    for i, group in enumerate(actual):
        if len(group) != counts[i]:
            raise ValueError(f"request {i}: expected {counts[i]} polls, observed {len(group)}")
    summary["result"] = "input_match_only"
    if args.control:
        changed = check_run(args.control, control, negative)
        # After the withheld Start, the game can legitimately poll differently.
        for i in range(start + 1):
            if [t for t, _ in changed[i]] != [t for t, _ in actual[i]]:
                raise ValueError(f"request {i}: control polling diverged before or at Start")
        summary["result"] = "input_and_control_match_only"
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("movie", type=Path)
    parser.add_argument("--seed", type=Path, help="frozen neutral headless JSON")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--write", type=Path, help="new private script directory")
    action.add_argument("--replay", type=Path, help="scripted headless JSON")
    parser.add_argument("--control", type=Path, help="withheld-Start headless JSON")
    action.add_argument("--run", type=Path, nargs=3, metavar=("EXE", "ROM", "NEW_DIR"),
                        help="run the pinned opening, withheld Start and repeat offline")
    parser.add_argument("--castle", action="store_true",
                        help="with --run, use the castle approach, centered stick and both repeats")
    parser.add_argument("--baseline", type=Path, help="compare --run against a frozen run directory")
    args = parser.parse_args()
    if args.baseline and not args.run:
        parser.error("--baseline needs --run")
    if args.castle and not args.run:
        parser.error("--castle needs --run")
    if bool(args.seed) != bool(args.write or args.replay) or (args.control and not args.replay):
        parser.error("pair --seed with --write or --replay, and --control with --replay")
    try:
        print(json.dumps(probe(args), sort_keys=True))
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
