#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the opening or castle approach from one archived SM64 recording.

Use --run for read-driven playback. The separate --seed experiment requires
the neutral schedule to reproduce exactly. Inspect the actual final scenes.
"""
import argparse
import json
from pathlib import Path
import runpy
from types import SimpleNamespace


replay = SimpleNamespace(**runpy.run_path(str(Path(__file__).with_name("poll_replay.py"))))
MOVIE = "8459b00348dedf80d0dab4181f79eb0c8507dd1256da389390b919bf66046555"
GAME = "17ce077343c6133f8c9f2d6d6d9a4ab62c8cd2aa57c40aea1f490b4c8bb21d91"
REQUESTS = 1280
LIMIT = replay.LIMIT
START = 117  # Zero-based sample, not a VI or a Pinch64 request.
STICK = 1611
CASTLE_REQUESTS = 3840
CASTLE_READS = 1774
STICK_REQUEST = 3514
CHANGED_SCANOUT = 3584
NEUTRAL = replay.NEUTRAL


def boot():
    return replay.Boot(GAME, ("eeprom", 512))


def opening(path):
    # The whole-file pin fixes the v3 header, power-on, one controller,
    # no Pak, and TAS Input Plugin 0.6. Never interpret the untested tail.
    data = replay.read(path, 562892)
    if len(data) != 562892 or replay.digest(data) != MOVIE:
        raise ValueError("expected the pinned US 120-star movie")
    prefix = data[1024:1024 + 4 * LIMIT]
    return [prefix[i:i + 4] for i in range(0, len(prefix), 4)]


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
    return replay.script(states, GAME, expansion)


def control_samples(samples, castle):
    control = samples.copy()
    if castle:
        for i in range(STICK, len(control)):
            control[i] = samples[i][:2] + bytes(2)
    else:
        control[START] = NEUTRAL
    return control


def run_route(paths, samples, baseline, castle):
    if replay.digest(replay.read(paths[1], 8388608)) != GAME:
        raise ValueError("expected the exact US image, big-endian DAT 0717")
    expected = (replay.Expected(STICK_REQUEST, CHANGED_SCANOUT, CASTLE_READS, CASTLE_READS)
                if castle else None)
    return replay.run(paths, boot(), CASTLE_REQUESTS if castle else REQUESTS, samples,
                      control_samples(samples, castle), baseline=baseline, expected=expected,
                      markers={START: "start_request", STICK: "stick_request"}, minimum=136,
                      repeats=2 if castle else 1, timeout=480 if castle else 240)


def probe(args):
    samples = opening(args.movie)
    summary = dict(movie_sha256=MOVIE, prefix_sha256=replay.digest(b"".join(samples)),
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

    seed, neutral = replay.load_run(args.seed, boot())
    replay.check_inputs(seed, neutral, [NEUTRAL] * len(neutral), {"source": "default"})
    counts = list(map(len, neutral))
    states, control, start = project(samples, counts)
    expansion = seed["expansion_pak"]
    positive, negative = script(states, expansion), script(control, expansion)
    summary.update(requests=len(counts), samples=sum(counts), start_request=start,
                   counts_sha256=replay.digest(bytes(counts)), script_sha256=replay.digest(positive),
                   control_sha256=replay.digest(negative), result="proposed")
    if args.write:
        dest = args.write.resolve()
        replay.private_directory(dest)
        (dest / "opening.txt").write_bytes(positive)
        (dest / "without-start.txt").write_bytes(negative)
        return summary

    def check_run(path, inputs, content):
        report, replies = replay.load_run(path, boot())
        if report["expansion_pak"] != expansion:
            raise ValueError("changed memory size")
        source = {"source": "script", "script_sha256": replay.digest(content)}
        replay.check_inputs(report, replies, inputs, source)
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
