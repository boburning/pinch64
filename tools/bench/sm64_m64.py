#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check one archived SM64 opening against private Pinch64 controller reports.

The neutral run proposes a schedule. A scripted run must independently reproduce
it. Even a perfect input match says nothing about the scene reached in-game.
"""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import struct


check_poll = runpy.run_path(str(Path(__file__).with_name("sweep.py")))["check_poll"]
MOVIE = "8459b00348dedf80d0dab4181f79eb0c8507dd1256da389390b919bf66046555"
GAME = "17ce077343c6133f8c9f2d6d6d9a4ab62c8cd2aa57c40aea1f490b4c8bb21d91"
LIMIT = 2048
START = 117  # Zero-based sample, not a VI or a Pinch64 request.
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
            or any(k in report for k in ("paks", "sd_card", "roundtrip", "buffered_eeprom"))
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
    report = json.loads(read(path, 16 * 1024 * 1024))
    if not isinstance(report, dict):
        raise ValueError("expected a headless report")
    return report, observations(report)


def probe(args):
    samples = opening(args.movie)
    summary = dict(movie_sha256=MOVIE, prefix_sha256=digest(b"".join(samples)),
                   sample_limit=LIMIT, start_sample=START, result="source_only")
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
        if dest.is_relative_to(Path(__file__).resolve().parents[2]):
            raise ValueError("keep scripts outside the checkout")
        dest.mkdir(mode=0o700)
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
    args = parser.parse_args()
    if bool(args.seed) != bool(args.write or args.replay) or (args.control and not args.replay):
        parser.error("pair --seed with --write or --replay, and --control with --replay")
    try:
        print(json.dumps(probe(args), sort_keys=True))
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
