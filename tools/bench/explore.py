#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Explore a cartridge from snapshots and keep the inputs that reach new code.

`run` plays one start segment from boot and then tries input segments
from the snapshots it has kept. A segment is kept when its retire record
holds enough pairs of PC and word that no kept record held before. A kept
segment's end is a snapshot that later rounds start from. The retire
records of the kept segments are the input of `map_build.py`.

`script` writes a start script of button presses at fixed fields.

`image` writes guest memory at the end of kept segments, picks the dumps
that hold the most retired pairs that the others lack, and joins them to
the cartridge image as `derived_image.py` does.

Everything follows from the image, the `pinch64` build, the options and
the seed. A second party who runs the same command gets the same
segments, records and digests, so a short command line stands for all of
it. The generator knows no game: an input segment is random held buttons
and stick positions of one of four styles. A change to what it draws
changes every recipe made with it, so `test_explore.py` pins its output
for some seeds. What a game needs to get
through its menus goes in a start script that the caller writes.

The output is JSON counts and digests. It names no path. The work
directory holds the scripts, retire records, snapshots and dumps of the
run: for a private game all of them are private.

Exit status: 0 when the run completed, 2 for usage, an input that cannot
be used or a `pinch64` run that failed.
"""
import hashlib
import json
import math
from pathlib import Path
import platform
import random
import runpy
import subprocess
import sys

derived = runpy.run_path(str(Path(__file__).with_name("derived_image.py")))
# One `Refusal` class for this tool and for what it calls there.
routes, Refusal = derived["routes"], derived["Refusal"]
FORMAT = "pinch64-explore"
VERSION = 1

# The controller's buttons as an input script writes them, and how likely
# a play segment holds each for one dwell.
BUTTONS = (("A", 0x8000, 0.30), ("B", 0x4000, 0.20), ("Z", 0x2000, 0.15), ("START", 0x1000, 0.02),
           ("UP", 0x0800, 0.06), ("DOWN", 0x0400, 0.06), ("LEFT", 0x0200, 0.06),
           ("RIGHT", 0x0100, 0.06), ("L", 0x0020, 0.03), ("R", 0x0010, 0.10),
           ("C_UP", 0x0008, 0.06), ("C_DOWN", 0x0004, 0.06), ("C_LEFT", 0x0002, 0.06),
           ("C_RIGHT", 0x0001, 0.06))
# Without START, the pad and L: what a walk segment may hold.
WALK = 0x8000 | 0x4000 | 0x2000 | 0x0010 | 0x000F
STICK = ((0, 0), (0, 80), (0, -80), (80, 0), (-80, 0), (57, 57), (-57, 57), (57, -57), (-57, -57))
STYLES = ("mash", "mash", "play", "play", "play", "walk", "idle")
DWELLS = (4, 8, 15, 30, 60, 90)
MASHED = (0x1000, 0x8000, 0x9000, 0x4000)
PAUSES = (8, 12, 20, 30)


def segment(rng, start, fields):
    """A style and the script lines of one input segment: `(field, buttons, x, y)`
    for fields from `start`, in order, before `start + fields`."""
    style = rng.choice(STYLES)
    lines, at = [], start
    while at < start + fields:
        if style == "idle":
            lines.append((at, 0, 0, 0))
            break
        if style == "mash":
            # A short press and a pause, as a player skips a screen.
            lines.append((at, rng.choice(MASHED), 0, 0))
            lines.append((at + 3, 0, 0, 0))
            at += rng.choice(PAUSES)
            continue
        dwell = rng.choice(DWELLS)
        buttons = 0
        for _, bit, chance in BUTTONS:
            if rng.random() < chance:
                buttons |= bit
        x, y = rng.choice(STICK) if rng.random() < 0.8 else (0, 0)
        if style == "walk":
            buttons &= WALK
        lines.append((at, buttons, x, y))
        if rng.random() < 0.3:
            lines.append((at + max(1, dwell // 2), 0, x, y))
        at += dwell
    kept, last = [], start - 1
    for line in lines:
        if last < line[0] < start + fields:
            kept.append(line)
            last = line[0]
    return style, kept


def script_text(lines):
    return "".join(f"{field} 0x{buttons:04X} {x} {y}\n" for field, buttons, x, y in lines)


def read_script(text, fields):
    """The lines of a start script: `FIELD 0xBUTTONS X Y`, fields rising."""
    lines, last = [], -1
    for row in text.splitlines():
        parts = row.split()
        try:
            field, buttons, x, y = int(parts[0]), int(parts[1], 16), int(parts[2]), int(parts[3])
        except (IndexError, ValueError):
            raise Refusal("a start script line is not FIELD 0xBUTTONS X Y") from None
        if len(parts) != 4 or not last < field < fields or not 0 <= buttons <= 0xFFFF:
            raise Refusal("a start script line is out of order or out of range")
        if not -128 <= x <= 127 or not -128 <= y <= 127:
            raise Refusal("a start script line is out of order or out of range")
        lines.append((field, buttons, x, y))
        last = field
    return lines


def presses(specs, hold, fields):
    """The lines of a script of button presses. Each of `specs` is
    `(first, every, count, buttons)`: `count` presses of `buttons`, `every`
    fields apart from field `first`, each held for `hold` fields. Presses
    may not overlap, and all lie before `fields`."""
    lines = []
    for first, every, times, buttons in specs:
        for n in range(times):
            lines.append((first + n * every, buttons, 0, 0))
            lines.append((first + n * every + hold, 0, 0, 0))
    lines.sort()
    for before, after in zip(lines, lines[1:]):
        if before[0] >= after[0] or (before[1] != 0) == (after[1] != 0):
            raise Refusal("two presses overlap")
    if lines and lines[-1][0] >= fields:
        raise Refusal("a press does not end before the last field")
    return lines


def digest(data):
    return hashlib.sha256(data).hexdigest()


def pairs_of(path):
    """The retired pairs of PC and word in a retire record."""
    try:
        record = json.loads(path.read_bytes())
        return {(pc, word) for pc, word, _ in record["instructions"]}
    except (OSError, ValueError, KeyError, TypeError):
        raise Refusal("a run wrote no readable retire record") from None


class Runner:
    """Runs `pinch64 cartridge run` for one image with fixed launch options."""

    def __init__(self, binary, image, launch):
        self.binary, self.image, self.launch = str(binary), str(image), list(launch)

    def run(self, fields, script, state, extra):
        command = [self.binary, "cartridge", "run", "--format", "json", *self.launch,
                   "--fields", str(fields), "--input", str(script), *extra]
        if state is not None:
            command += ["--state", str(state)]
        try:
            done = subprocess.run([*command, self.image], capture_output=True, check=False)
        except OSError:
            raise Refusal("could not run the pinch64 binary") from None
        if done.returncode != 0:
            raise Refusal(f"a pinch64 run ended with status {done.returncode}")


def play(runner, folder, lines, start, end, state):
    """Run fields `start` to `end` with `lines` as the whole input, recording
    what retires there and writing a snapshot before the last field."""
    folder.mkdir(parents=True)
    script = folder / "input.script"
    script.write_bytes(script_text(lines).encode("ascii"))
    runner.run(end, script, state, ["--retire-record", str(folder / "retire.json"),
                                    "--retire-from", str(start),
                                    "--state-out", f"{end - 1}={folder / 'state'}"])
    return folder / "retire.json"


def weights(pool):
    """How likely each snapshot of `pool` is drawn: one that found much and
    was tried little is tried more, and a later one more than an earlier."""
    return [math.sqrt(1 + node["new"]) / (1 + node["visits"]) * (1 + n / len(pool))
            for n, node in enumerate(pool)]


def explore(runner, work, image_digest, options, start_lines):
    """Explore and return the manifest. `options` holds `seed`, `rounds`,
    `tries`, `fields`, `start_fields`, `keep` and `last`."""
    rng = random.Random(options["seed"])
    # Each node: its lines from boot, the field its snapshot stands before,
    # and how often a later segment started from it.
    record = play(runner, work / "nodes" / "0000", start_lines, 0, options["start_fields"], None)
    covered = pairs_of(record)
    nodes = [{"id": 0, "parent": None, "style": "start", "start": 0,
              "end": options["start_fields"] - 1, "new": len(covered), "lines": start_lines,
              "visits": 0, "folder": work / "nodes" / "0000"}]
    trials = fields_run = 0
    fields_run += options["start_fields"]
    for _ in range(options["rounds"]):
        pool = nodes[-options["last"]:] if options["last"] else nodes
        for parent in rng.choices(pool, weights(pool), k=options["tries"]):
            parent["visits"] += 1
            trials += 1
            start = parent["end"]
            style, added = segment(rng, start, options["fields"])
            lines = [line for line in parent["lines"] if line[0] < start] + added
            folder = work / "trials" / f"{trials:05d}"
            record = play(runner, folder, lines, start, start + options["fields"],
                          parent["folder"] / "state")
            fields_run += options["fields"]
            found = pairs_of(record)
            new = len(found - covered)
            if new >= options["keep"]:
                covered |= found
                kept = work / "nodes" / f"{len(nodes):04d}"
                folder.rename(kept)
                nodes.append({"id": len(nodes), "parent": parent["id"], "style": style,
                              "start": start, "end": start + options["fields"] - 1, "new": new,
                              "lines": lines, "visits": 0, "folder": kept})
            else:
                for name in ("state", "retire.json"):
                    (folder / name).unlink()
    listed = []
    for node in nodes:
        folder = node["folder"]
        listed.append({key: node[key] for key in ("id", "parent", "style", "start", "end", "new")}
                      | {"script_sha256": digest((folder / "input.script").read_bytes()),
                         "record_sha256": digest((folder / "retire.json").read_bytes())})
    return {"format": FORMAT, "version": VERSION, "image_sha256": image_digest,
            # The draws are pinned by a test on the versions it runs on,
            # not by a guarantee of Python's: a recipe states this one.
            "python": platform.python_version(),
            "options": options, "start_script_sha256": digest(script_text(start_lines).encode()),
            "trials": trials, "fields_run": fields_run, "pairs": len(covered), "nodes": listed}


def choose(pairs, held, least, most):
    """Greedily pick the dumps that hold the most pairs no picked dump holds.

    `held` maps a node to the set of pairs its dump holds. Stop when the
    best gain is under `least` or `most` are picked. Ties go to the
    earlier node. Return the picked nodes in ascending order and the
    pairs that none of them holds.
    """
    picked, covered = [], set()
    while len(picked) < most:
        best = max(sorted(held), key=lambda node: len(held[node] - covered), default=None)
        if best is None or len(held[best] - covered) < max(least, 1):
            break
        picked.append(best)
        covered |= held[best]
    return sorted(picked), len(pairs - covered)


def physical(pc, size):
    """The RDRAM offset of a KSEG0 or KSEG1 address, or `None`."""
    offset = pc & 0x1FFF_FFFF
    return offset if pc >> 29 in (4, 5) and offset + 4 <= size else None


def image(runner, work, data, manifest, size, least, most):
    """Dump memory after each kept segment, choose dumps and join them."""
    pairs = set()
    for node in manifest["nodes"]:
        record = work / "nodes" / f"{node['id']:04d}" / "retire.json"
        if digest(routes["read_bytes"](record)) != node["record_sha256"]:
            raise Refusal("a kept retire record is not the one the manifest names")
        pairs |= pairs_of(record)
    pairs = {pair for pair in pairs if physical(pair[0], size) is not None}
    held, dumps = {}, {}
    for node in manifest["nodes"]:
        folder = work / "nodes" / f"{node['id']:04d}"
        dump = folder / f"memory-{size:x}.bin"
        if digest(routes["read_bytes"](folder / "input.script")) != node["script_sha256"]:
            raise Refusal("a kept script is not the one the manifest names")
        # A dump left by an earlier call is not evidence of this run, so
        # each is made again: memory after field `end`, one field past
        # the snapshot.
        dump.unlink(missing_ok=True)
        runner.run(node["end"] + 1, folder / "input.script", folder / "state",
                   ["--memory", f"0:{size:#x}", "--memory-out", str(dump)])
        dumps[node["id"]] = routes["read_bytes"](dump)
        if len(dumps[node["id"]]) != size:
            raise Refusal("a memory dump in the work directory is not whole")
        held[node["id"]] = {
            (pc, word) for pc, word in pairs
            if dumps[node["id"]][physical(pc, size):physical(pc, size) + 4]
            == word.to_bytes(4, "big")}
    picked, lacking = choose(pairs, held, least, most)
    if not picked:
        raise Refusal("no dump holds retired code")
    whole, layout = derived["derive"](data, [dumps[node] for node in picked])
    by_id = {node["id"]: node for node in manifest["nodes"]}
    for node, part in zip(picked, layout["parts"]):
        part["node"] = node
        part["fields"] = by_id[node]["end"] + 1
        part["script_sha256"] = by_id[node]["script_sha256"]
        part["holds_pairs"] = len(held[node])
    layout["memory_pairs"] = len(pairs)
    layout["memory_pairs_in_no_part"] = lacking
    return whole, layout


def load_manifest(work):
    try:
        manifest = json.loads((work / "manifest.json").read_bytes())
    except (OSError, ValueError):
        raise Refusal("the work directory holds no manifest of a completed run") from None
    if not isinstance(manifest, dict) or manifest.get("format") != FORMAT:
        raise Refusal("the work directory holds no manifest of a completed run")
    return manifest


def count(text, least, most, what):
    if not text.isascii() or not text.isdigit() or not least <= int(text) <= most:
        raise Refusal(f"{what} is not a count from {least} to {most}")
    return int(text)


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", allow_abbrev=False)
    join = commands.add_parser("image", allow_abbrev=False)
    for command in (run, join):
        command.add_argument("--binary", type=Path, required=True, metavar="PINCH64")
        command.add_argument("--work", type=Path, required=True, metavar="DIR")
        command.add_argument("--no-render", action="store_true",
                             help="run without --render, for a guest that needs no renderer")
        command.add_argument("--expansion-pak", action="store_true")
        command.add_argument("image", type=Path, metavar="IMAGE")
    run.add_argument("--seed", default="0")
    run.add_argument("--rounds", default="10")
    run.add_argument("--tries", default="1", help="segments tried in each round")
    run.add_argument("--fields", default="600", help="fields in each segment")
    run.add_argument("--keep", default="50", help="new pairs that keep a segment")
    run.add_argument("--last", default="0",
                     help="start only from the N latest snapshots; 0 for any")
    run.add_argument("--start-fields", default="600", help="fields of the start segment")
    run.add_argument("--start-script", type=Path, metavar="SCRIPT",
                     help="input of the start segment; without it the controller rests")
    write = commands.add_parser("script", allow_abbrev=False)
    write.add_argument("--out", type=Path, required=True, metavar="SCRIPT")
    write.add_argument("--fields", required=True, help="fields of the segment it is for")
    write.add_argument("--hold", default="3", help="fields each press is held")
    write.add_argument("presses", nargs="+", metavar="FIRST:EVERY:COUNT:BUTTONS",
                       help="COUNT presses of BUTTONS (hexadecimal), EVERY fields from FIRST")
    join.add_argument("--out", type=Path, required=True, metavar="DERIVED")
    join.add_argument("--min-gain", default="40", help="new pairs that add a dump")
    join.add_argument("--max-dumps", default="10")
    args = parser.parse_args()
    if args.command == "script":
        try:
            fields = count(args.fields, 2, 10_000_000, "--fields")
            specs = []
            for text in args.presses:
                parts = text.split(":")
                if len(parts) != 4:
                    raise Refusal("a press is not FIRST:EVERY:COUNT:BUTTONS")
                try:
                    buttons = int(parts[3], 16)
                except ValueError:
                    raise Refusal("a press is not FIRST:EVERY:COUNT:BUTTONS") from None
                if not 0 < buttons <= 0xFFFF:
                    raise Refusal("a press names no button")
                specs.append((count(parts[0], 0, fields, "FIRST"), count(parts[1], 1, fields, "EVERY"),
                              count(parts[2], 1, fields, "COUNT"), buttons))
            text = script_text(presses(specs, count(args.hold, 1, fields, "--hold"), fields))
            try:
                derived["write_new"](args.out, text.encode("ascii"))
            except Refusal:
                raise Refusal("could not create the script: it must be a new file") from None
        except Refusal as error:
            parser.exit(2, f"{error}\n")
        print(json.dumps({"format": FORMAT, "version": VERSION, "lines": text.count("\n"),
                          "script_sha256": digest(text.encode("ascii"))}, indent=1))
        return 0
    try:
        try:
            data = routes["read_bytes"](args.image)
        except Refusal as error:
            raise Refusal(f"image: {error}") from None
        launch = ([] if args.no_render else ["--render"]) + (
            ["--expansion-pak"] if args.expansion_pak else [])
        runner = Runner(args.binary, args.image, launch)
        if args.command == "run":
            options = {"seed": count(args.seed, 0, 2**32 - 1, "--seed"),
                       "rounds": count(args.rounds, 0, 100_000, "--rounds"),
                       "tries": count(args.tries, 1, 64, "--tries"),
                       "fields": count(args.fields, 2, 1_000_000, "--fields"),
                       "start_fields": count(args.start_fields, 2, 10_000_000, "--start-fields"),
                       "keep": count(args.keep, 1, 2**32, "--keep"),
                       "last": count(args.last, 0, 100_000, "--last"),
                       "launch": launch}
            lines = []
            if args.start_script is not None:
                try:
                    text = routes["read_bytes"](args.start_script).decode("ascii")
                except (Refusal, ValueError):
                    raise Refusal("start script: could not read it as text") from None
                lines = read_script(text, options["start_fields"])
            try:
                args.work.mkdir()
            except OSError:
                raise Refusal("could not create the work directory: it must be new") from None
            result = explore(runner, args.work, digest(data), options, lines)
            (args.work / "manifest.json").write_bytes(
                (json.dumps(result, indent=1) + "\n").encode("ascii"))
        else:
            manifest = load_manifest(args.work)
            if manifest.get("image_sha256") != digest(data):
                raise Refusal("the work directory is of another image")
            if manifest.get("options", {}).get("launch") != launch:
                raise Refusal("the run had other launch options")
            size = 0x80_0000 if args.expansion_pak else 0x40_0000
            whole, result = image(runner, args.work, data, manifest, size,
                                  count(args.min_gain, 0, 2**32, "--min-gain"),
                                  count(args.max_dumps, 1, 64, "--max-dumps"))
            derived["write_new"](args.out, whole)
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except MemoryError:
        parser.exit(2, "input too large\n")
    except OSError:
        # The message of the error would name a path.
        parser.exit(2, "a file of the work directory could not be read or written\n")
    print(json.dumps(result, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
