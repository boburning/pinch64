#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Explore a cartridge from snapshots and keep the inputs that reach new code.

`run` plays one start segment from boot or a supplied `--start-state`,
then tries input segments from the snapshots it has kept. A segment is kept when its retire record
holds enough pairs of PC and word that no kept record held before. A kept
segment's end is a snapshot that later rounds start from. The retire
records of the kept segments are the input of `map_build.py`. `run
--resume` continues an interrupted run with the identical local recipe,
replaying completed choices without rerunning the guest.

`script` writes a start script of button presses at fixed fields.

`image` writes guest memory at the end of kept segments, picks the dumps
that hold the most retired pairs that the others lack, and joins them to
the cartridge image as `derived_image.py` does.

Everything follows from the image, the `pinch64` build, the options,
the seed and the initial state (if supplied). A second party who runs the same command gets the same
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
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import runpy
import shutil
import subprocess
import sys
import tempfile

derived = runpy.run_path(str(Path(__file__).with_name("derived_image.py")))
# One `Refusal` class for this tool and for what it calls there.
routes, Refusal = derived["routes"], derived["Refusal"]
FORMAT = "pinch64-explore"
VERSION = 1
# A deep-start manifest explicitly identifies the checkpoint. Its scripts
# start there rather than at boot; boot recipes remain version 1.
DEEP_VERSION = 2
STATE_LIMIT = 64 * 1024 * 1024  # headless cartridge state.rs
MAX_REQUESTS = 2**32 - 1
# Local journal format, separate from the reproducible scorer manifest.
JOURNAL_VERSION = 1
JOURNAL_JSON_LIMIT = 64 * 1024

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


def read_script(text, fields, first=0):
    """Start script lines at absolute fields in `first..fields`, rising."""
    lines, last = [], first - 1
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


def pairs_of(path, span=None):
    """Retired pairs; deep-start runs also check the actual counted span."""
    try:
        record = json.loads(path.read_bytes())
        if span is not None:
            start, end = span
            if (not isinstance(record, dict) or record.get("format") != "pinch64-retire-record"
                    or type(record.get("version")) is not int or record["version"] != 2
                    or type(record.get("from_request")) is not int
                    or type(record.get("requests")) is not int or record["from_request"] != start
                    or record["requests"] != end - start):
                raise Refusal("a deep-start retire record does not cover the requested post-start span")
        rows = record["instructions"]
        if not isinstance(rows, list):
            raise ValueError
        pairs = set()
        for pc, word, count in rows:
            if (type(pc) is not int or type(word) is not int or type(count) is not int
                    or not 0 <= pc < 2**32 or not 0 <= word < 2**32 or not 0 < count < 2**64):
                raise ValueError
            pairs.add((pc, word))
        return pairs
    except Refusal:
        raise
    except (OSError, ValueError, KeyError, TypeError):
        raise Refusal("a run wrote no readable retire record") from None


def read_start_state(path, launch):
    """Check the headless state envelope and return its path and identity.

    The actual headless restore checks the trusted snapshot's build,
    cartridge, machine and launch compatibility. Do not try to decode its
    private machine bytes here or execute a separate probe.
    """
    try:
        path = path.resolve(strict=True)
        if not path.is_file():
            raise OSError
        with path.open("rb") as source:
            data = source.read(STATE_LIMIT + 1)
        if len(data) > STATE_LIMIT:
            raise ValueError
        version, checksum, covered = data.split(b"\n", 2)
        if version != b"pinch64-cartridge-state 1" or checksum != b"sha256 " + digest(covered).encode("ascii"):
            raise ValueError
        request_line, scale_line, snapshot = covered.split(b"\n", 2)
        request = request_line.removeprefix(b"request ")
        if (not request_line.startswith(b"request ") or not request.isdigit()
                or len(request) > 10 or int(request) > MAX_REQUESTS or not snapshot):
            raise ValueError
        if not scale_line.startswith(b"render-scale "):
            raise ValueError
        scale = scale_line.removeprefix(b"render-scale ")
        if scale not in (b"none", b"1", b"2"):
            raise ValueError
    except (OSError, ValueError, RuntimeError):
        raise Refusal("start state is missing, damaged or not a supported headless cartridge state") from None
    # This explorer only uses the headless default render scale (1).
    expected = b"1" if "--render" in launch else b"none"
    if scale != expected:
        raise Refusal("start state has other render options; use a state with the explorer's render choice and scale")
    return path, {"sha256": digest(data), "request": int(request),
                  "render_scale": None if scale == b"none" else int(scale)}


def checked_snapshot(path, launch, request, expected_sha256=None):
    """Require the exact deep snapshot boundary before it can be reused."""
    if path.is_symlink():
        raise Refusal("a deep-start snapshot is not a regular state file")
    _, state = read_start_state(path, launch)
    if state["request"] != request:
        raise Refusal("a deep-start snapshot is not at the expected request")
    if expected_sha256 is not None and state["sha256"] != expected_sha256:
        raise Refusal("a kept state is not the one the manifest names")
    return state["sha256"]


def resolve_binary(name):
    """Use one executable for both commands and for the recipe hash.

    A bare name uses the host executable search policy, not an arbitrary
    local file. An explicit path (including ./name) names that file instead.
    Keep the original argument string so Path does not erase the ./ prefix.
    """
    try:
        located = shutil.which(name)
        if located is None:
            raise OSError
        binary = Path(located).resolve(strict=True)
        if not binary.is_file():
            raise OSError
        return binary
    except (OSError, RuntimeError):
        raise Refusal("could not resolve the pinch64 binary") from None


class Runner:
    """Runs `pinch64 cartridge run` for one image with fixed launch options."""

    def __init__(self, binary, image, launch, lock_fd=None):
        self.binary, self.image, self.launch = str(binary), str(image), list(launch)
        # On POSIX, a worker that outlives an interrupted explorer holds
        # the same lock until it exits, so resume cannot race its writes.
        self.worker_options = {} if lock_fd is None else {"pass_fds": (lock_fd,)}

    def run(self, fields, script, state, extra):
        command = [self.binary, "cartridge", "run", "--format", "json", *self.launch,
                   "--fields", str(fields), "--input", str(script), *extra]
        if state is not None:
            command += ["--state", str(state)]
        try:
            done = subprocess.run([*command, self.image], capture_output=True, check=False,
                                  **self.worker_options)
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


def encoded_json(value):
    """Canonical encoding for local recipe and receipt comparisons."""
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode("ascii")


def manifest_bytes(result):
    return (json.dumps(result, indent=1) + "\n").encode("ascii")


def file_digest(path, nonempty=False):
    if path.is_symlink() or not path.is_file() or (nonempty and not path.stat().st_size):
        raise Refusal("an expected file is missing or incomplete")
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def unique_object(pairs):
    value = dict(pairs)
    if len(value) != len(pairs):
        raise ValueError("duplicate JSON member")
    return value


def read_json(path, what):
    try:
        if path.is_symlink() or not path.is_file():
            raise ValueError
        # Recipe, progress and receipt metadata are small, unlike the
        # existing manifest and guest retire records.
        with path.open("rb") as source:
            data = source.read(JOURNAL_JSON_LIMIT + 1)
        if len(data) > JOURNAL_JSON_LIMIT:
            raise ValueError
        return json.loads(data, object_pairs_hook=unique_object)
    except (OSError, ValueError, RecursionError):
        raise Refusal(f"the work directory has no readable {what}") from None


def atomic_write(work, name, data):
    # All temporary output is on the same filesystem as its destination.
    with tempfile.TemporaryDirectory(prefix=".pending-", dir=work) as pending:
        temporary = Path(pending) / name
        temporary.write_bytes(data)
        temporary.replace(work / name)


@contextmanager
def work_lock(work):
    """Serialize run/resume writers; a process exit releases the OS lock."""
    path = work / ".run.lock"
    if path.is_symlink():
        raise Refusal("the work directory has an invalid run lock")
    with path.open("a+b") as lock:
        try:
            if os.name == "nt":
                import msvcrt
                # The same byte is locked even when the file is empty.
                lock.seek(0)
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(lock.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            raise Refusal("another run is using the work directory") from None
        # Closing releases the lock, including on an exception. The child
        # gets this descriptor only on POSIX (see Runner).
        yield None if os.name == "nt" else lock.fileno()


def recipe_for(binary, image_digest, options, start_lines, start_source_digest, start_state=None):
    """Local, path-free identity. Do not add it to the scorer's manifest."""
    source = Path(__file__).resolve().parent
    recipe = {"format": FORMAT, "journal_version": JOURNAL_VERSION,
            "version": VERSION, "image_sha256": image_digest,
            "binary_sha256": file_digest(binary, nonempty=True),
            "options": options,
            "start_script_sha256": digest(script_text(start_lines).encode("ascii")),
            "start_source_sha256": start_source_digest,
            "python": platform.python_version(), "implementation": platform.python_implementation(),
            "python_sha256": file_digest(Path(sys.executable).resolve(), nonempty=True),
            "random_sha256": file_digest(Path(random.__file__).resolve(), nonempty=True),
            "tools": {name: file_digest(source / name, nonempty=True)
                      for name in ("explore.py", "derived_image.py", "route_compare.py")}}
    if start_state is not None:
        recipe.update(version=DEEP_VERSION, start_state=start_state)
    return recipe


class Journal:
    """An attempt commits by renaming its complete, sealed directory.

    Read the committed prefix in attempt order. A kept attempt's directory
    is in nodes; a rejected attempt has just its input and receipt in trials.
    A pending directory is never evidence, even if its guest run finished.
    """

    def __init__(self, work, recipe_sha256, total, deep_launch=None):
        self.work, self.recipe_sha256, self.deep_launch = work, recipe_sha256, deep_launch
        self.entries = {}
        self.prepared = False
        for kind in ("nodes", "trials"):
            root = work / kind
            if not root.exists() and not root.is_symlink():
                continue
            if root.is_symlink() or not root.is_dir():
                raise Refusal("the work directory has invalid committed attempts")
            for folder in root.iterdir():
                if folder.is_symlink() or not folder.is_dir():
                    raise Refusal("the work directory has invalid committed attempts")
                sealed = read_json(folder / "receipt.json", "committed attempt receipt")
                if not isinstance(sealed, dict) or set(sealed) != {"receipt", "sha256"}:
                    raise Refusal("a committed attempt receipt is invalid")
                receipt = sealed["receipt"]
                if (not isinstance(receipt, dict)
                        or sealed["sha256"] != digest(encoded_json(receipt))
                        or receipt.get("recipe_sha256") != recipe_sha256):
                    raise Refusal("a committed attempt receipt is invalid")
                attempt = receipt.get("attempt")
                if type(attempt) is not int or not 0 <= attempt < total or attempt in self.entries:
                    raise Refusal("the work directory has invalid committed attempts")
                self.entries[attempt] = (folder, receipt)
        if any(attempt not in self.entries for attempt in range(len(self.entries))):
            raise Refusal("the work directory has a gap in committed attempts")
        # A redundant watermark catches missing tail artifacts. A killed
        # writer can leave it exactly one attempt behind the atomic rename;
        # that complete attempt is still committed and never rerun.
        progress = work / "progress.json"
        self.progress = None
        if progress.exists() or progress.is_symlink():
            value = read_json(progress, "attempt progress")
            count = value.get("committed") if isinstance(value, dict) else None
            if type(count) is not int or not 0 <= count <= len(self.entries) <= count + 1:
                raise Refusal("the work directory has inconsistent attempt progress")
            last = self.entries[count - 1][1] if count else None
            if encoded_json(value) != encoded_json(self.progress_value(count, last)):
                raise Refusal("the work directory has inconsistent attempt progress")
            self.progress = count
        elif self.entries or (work / "recipe.json").exists():
            raise Refusal("the work directory has missing attempt progress")
        complete = work / "manifest.json"
        if complete.exists() or complete.is_symlink():
            if len(self.entries) != total or self.progress != total:
                raise Refusal("the completed manifest has missing committed attempts")

    def progress_value(self, count, last):
        return {"recipe_sha256": self.recipe_sha256, "committed": count,
                "last_receipt_sha256": digest(encoded_json(last)) if last is not None else None}

    def mark_progress(self, count, last):
        atomic_write(self.work, "progress.json", manifest_bytes(self.progress_value(count, last)))
        self.progress = count

    def prepare(self):
        if not self.prepared:
            # The caller holds the run lock and has verified the committed
            # prefix. These reserved paths can contain only uncommitted work.
            for path in self.work.glob(".pending-*"):
                if path.is_symlink() or not path.is_dir():
                    raise Refusal("the work directory has an invalid pending attempt")
                shutil.rmtree(path)
            count = len(self.entries)
            if self.progress != count:
                self.mark_progress(count, self.entries[count - 1][1] if count else None)
            self.prepared = True

    def destination(self, attempt, kept, next_id):
        return (self.work / "nodes" / f"{next_id:04d}" if kept else
                self.work / "trials" / f"{attempt:05d}")

    @staticmethod
    def artifact_paths(folder, kept, *, receipt, allow_dumps=False):
        names = ("input.script", "retire.json", "state") if kept else ("input.script",)
        expected = set(names) | ({"receipt.json"} if receipt else set())
        actual = {path.name for path in folder.iterdir()}
        # image may have derived a dump after a completed run. It always
        # regenerates dumps and they are not journal evidence. A new guest
        # exploration must not provide extra files, not even these names.
        if kept and allow_dumps:
            actual -= {"memory-400000.bin", "memory-800000.bin"}
        if actual != expected:
            raise Refusal("an attempt has missing or unexpected files")
        for name in expected:
            path = folder / name
            if path.is_symlink() or not path.is_file() or (name != "input.script" and not path.stat().st_size):
                raise Refusal("an attempt has missing or incomplete files")
        return {name: folder / name for name in names}

    @classmethod
    def files(cls, folder, kept, *, receipt, allow_dumps=False, state_sha256=None):
        # Deep state validation already computed the whole-file hash.
        return {name: state_sha256 if name == "state" and state_sha256 is not None else
                file_digest(path, nonempty=name != "input.script") for name, path in
                cls.artifact_paths(folder, kept, receipt=receipt, allow_dumps=allow_dumps).items()}

    def attempt(self, runner, attempt, parent, style, lines, start, end, covered, next_id, keep,
                initial_state=None):
        if end > MAX_REQUESTS:
            raise Refusal("a segment would exceed the headless request count")
        identity = {"recipe_sha256": self.recipe_sha256, "attempt": attempt,
                    "parent": None if parent is None else parent["id"],
                    "style": style, "start": start, "end": end - 1}
        script_sha256 = digest(script_text(lines).encode("ascii"))
        span = (start, end) if self.deep_launch is not None else None
        if attempt in self.entries:
            folder, receipt = self.entries[attempt]
            new = receipt.get("new")
            if type(new) is not int or new < 0:
                raise Refusal("a committed attempt receipt is invalid")
            kept = attempt == 0 or new >= keep
            if folder != self.destination(attempt, kept, next_id):
                raise Refusal("a committed attempt has an unexpected destination")
            state_sha256 = (checked_snapshot(folder / "state", self.deep_launch, end - 1)
                            if kept and span is not None else None)
            files = self.files(folder, kept, receipt=True, allow_dumps=True, state_sha256=state_sha256)
            expected = identity | {"new": new, "node": next_id if kept else None, "files": files}
            if files["input.script"] != script_sha256 or encoded_json(receipt) != encoded_json(expected):
                raise Refusal("a committed attempt does not match its receipt and seeded input")
            found = pairs_of(folder / "retire.json", span) if kept else set()
            if kept and new != len(found - covered):
                raise Refusal("a committed attempt has inconsistent coverage")
        else:
            # The entire existing prefix has now been checked. Run on a
            # new path; interruption before rename cannot commit anything.
            self.prepare()
            with tempfile.TemporaryDirectory(prefix=".pending-", dir=self.work) as pending:
                temporary = Path(pending) / "attempt"
                record = play(runner, temporary, lines, start, end,
                              initial_state if parent is None else parent["folder"] / "state")
                # A zero exit status is not enough. Before using or
                # discarding any output, validate exactly what the worker
                # supplied. Deep attempts must also demonstrate the
                # planned snapshot boundary, even when rejected.
                self.artifact_paths(temporary, True, receipt=False)
                state_sha256 = (checked_snapshot(temporary / "state", self.deep_launch, end - 1)
                                if span is not None else None)
                found = pairs_of(record, span)
                new = len(found - covered)
                kept = attempt == 0 or new >= keep
                if not kept:
                    for name in ("state", "retire.json"):
                        (temporary / name).unlink()
                files = self.files(temporary, kept, receipt=False, state_sha256=state_sha256)
                if files["input.script"] != script_sha256:
                    raise Refusal("a run changed its input script")
                receipt = identity | {"new": new, "node": next_id if kept else None, "files": files}
                with (temporary / "receipt.json").open("xb") as target:
                    target.write(encoded_json({"receipt": receipt, "sha256": digest(encoded_json(receipt))}) + b"\n")
                self.artifact_paths(temporary, kept, receipt=True)
                folder = self.destination(attempt, kept, next_id)
                folder.parent.mkdir(exist_ok=True)
                if folder.exists() or folder.is_symlink():
                    raise Refusal("a committed attempt already occupies the destination")
                temporary.rename(folder)
                self.mark_progress(attempt + 1, receipt)
        return (folder, found, new, files) if kept else (None, set(), new, files)


def explore(runner, work, image_digest, options, start_lines, recipe_sha256=None, start_state=None):
    """Explore and return the same manifest for fresh and resumed runs.

    Replay the random draws and the effect of each committed attempt, not
    its guest execution. The whole batch of parents is drawn at the start
    of a round, before any visit or coverage changes in that round.
    """
    rng = random.Random(options["seed"])
    initial_path, initial_identity = start_state if start_state is not None else (None, None)
    first = initial_identity["request"] if initial_identity is not None else 0
    start_end = first + options["start_fields"]
    if recipe_sha256 is None:
        # The in-process test runner has no binary or source recipe.
        identity = [image_digest, options, start_lines]
        if initial_identity is not None:
            identity.append(initial_identity)
        recipe_sha256 = digest(encoded_json(identity))
    journal = Journal(work, recipe_sha256, 1 + options["rounds"] * options["tries"],
                      deep_launch=options["launch"] if initial_identity is not None else None)
    folder, covered, new, files = journal.attempt(runner, 0, None, "start", start_lines, first,
                                                start_end, set(), 0, options["keep"], initial_state=initial_path)
    # Each node: its lines from the initial start, the absolute field its
    # snapshot stands before, and how often a later segment started from it.
    nodes = [{"id": 0, "parent": None, "style": "start", "start": first,
              "end": start_end - 1, "new": new, "lines": start_lines,
              "visits": 0, "folder": folder, "script_sha256": files["input.script"],
              "record_sha256": files["retire.json"], "state_sha256": files["state"]}]
    trials = 0
    fields_run = options["start_fields"]
    for _ in range(options["rounds"]):
        pool = nodes[-options["last"]:] if options["last"] else nodes
        for parent in rng.choices(pool, weights(pool), k=options["tries"]):
            parent["visits"] += 1
            trials += 1
            start = parent["end"]
            style, added = segment(rng, start, options["fields"])
            lines = [line for line in parent["lines"] if line[0] < start] + added
            kept, found, new, files = journal.attempt(runner, trials, parent, style, lines, start,
                                                       start + options["fields"], covered, len(nodes), options["keep"])
            fields_run += options["fields"]
            if kept is not None:
                covered |= found
                nodes.append({"id": len(nodes), "parent": parent["id"], "style": style,
                              "start": start, "end": start + options["fields"] - 1, "new": new,
                              "lines": lines, "visits": 0, "folder": kept,
                              "script_sha256": files["input.script"], "record_sha256": files["retire.json"],
                              "state_sha256": files["state"]})
    keys = ("id", "parent", "style", "start", "end", "new", "script_sha256", "record_sha256")
    if initial_identity is not None:
        keys += ("state_sha256",)
    listed = [{key: node[key] for key in keys} for node in nodes]
    journal.prepare()
    manifest = {"format": FORMAT, "version": VERSION, "image_sha256": image_digest,
            # The draws are pinned by a test on the versions it runs on,
            # not by a guarantee of Python's: a recipe states this one.
            "python": platform.python_version(),
            "options": options, "start_script_sha256": digest(script_text(start_lines).encode()),
            "trials": trials, "fields_run": fields_run, "pairs": len(covered), "nodes": listed}
    if initial_identity is not None:
        manifest.update(version=DEEP_VERSION, start_state=initial_identity)
    return manifest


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
        span = (node["start"], node["end"] + 1) if manifest.get("version") == DEEP_VERSION else None
        pairs |= pairs_of(record, span)
        if span is not None:
            # A wrong saved request would run extra fields before a dump.
            # Check every deep state before any dump is made. The engine
            # still owns semantic validation of the restore.
            if not routes["matches"](routes["SHA256"], node.get("state_sha256")):
                raise Refusal("the deep-start manifest has no kept state identity")
            checked_snapshot(record.with_name("state"), manifest["options"]["launch"], node["end"],
                             node["state_sha256"])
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
    if manifest.get("version") == DEEP_VERSION:
        layout["start_state"] = manifest["start_state"]
    return whole, layout


def load_manifest(work):
    try:
        manifest = json.loads((work / "manifest.json").read_bytes())
    except (OSError, ValueError):
        raise Refusal("the work directory holds no manifest of a completed run") from None
    if not isinstance(manifest, dict) or manifest.get("format") != FORMAT:
        raise Refusal("the work directory holds no manifest of a completed run")
    if type(manifest.get("version")) is not int or manifest["version"] not in (VERSION, DEEP_VERSION):
        raise Refusal("the completed manifest has an unsupported version")
    if manifest["version"] == DEEP_VERSION:
        state = manifest.get("start_state")
        options, nodes = manifest.get("options"), manifest.get("nodes")
        launch = options.get("launch") if isinstance(options, dict) else None
        scale = 1 if isinstance(launch, list) and "--render" in launch else None
        if (not isinstance(state, dict) or set(state) != {"sha256", "request", "render_scale"}
                or not routes["matches"](routes["SHA256"], state["sha256"])
                or type(state["request"]) is not int or not 0 <= state["request"] <= MAX_REQUESTS
                or encoded_json(state["render_scale"]) != encoded_json(scale)
                or not isinstance(launch, list) or not isinstance(nodes, list) or not nodes
                or not isinstance(nodes[0], dict) or nodes[0].get("start") != state["request"]):
            raise Refusal("the deep-start manifest has no valid start state identity")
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
        command.add_argument("--binary", required=True, metavar="PINCH64")
        command.add_argument("--work", type=Path, required=True, metavar="DIR")
        command.add_argument("--no-render", action="store_true",
                             help="run without --render, for a guest that needs no renderer")
        command.add_argument("--expansion-pak", action="store_true")
        command.add_argument("image", type=Path, metavar="IMAGE")
    run.add_argument("--resume", action="store_true", help="resume the same recipe in an existing work directory")
    run.add_argument("--seed", default="0")
    run.add_argument("--rounds", default="10")
    run.add_argument("--tries", default="1", help="segments tried in each round")
    run.add_argument("--fields", default="600", help="fields in each segment")
    run.add_argument("--keep", default="50", help="new pairs that keep a segment")
    run.add_argument("--last", default="0",
                     help="start only from the N latest snapshots; 0 for any")
    run.add_argument("--start-fields", default="600", help="fields to execute in the start segment")
    run.add_argument("--start-state", type=Path, metavar="STATE",
                     help="trusted same-build headless --state-out file to start from instead of boot")
    run.add_argument("--start-script", type=Path, metavar="SCRIPT",
                     help="absolute-field input of the start segment; without it the controller rests")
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
        binary = resolve_binary(args.binary)
        runner = Runner(binary, args.image, launch)
        if args.command == "run":
            options = {"seed": count(args.seed, 0, 2**32 - 1, "--seed"),
                       "rounds": count(args.rounds, 0, 100_000, "--rounds"),
                       "tries": count(args.tries, 1, 64, "--tries"),
                       "fields": count(args.fields, 2, 1_000_000, "--fields"),
                       "start_fields": count(args.start_fields, 2, 10_000_000, "--start-fields"),
                       "keep": count(args.keep, 1, 2**32, "--keep"),
                       "last": count(args.last, 0, 100_000, "--last"),
                       "launch": launch}
            start_state = read_start_state(args.start_state, launch) if args.start_state is not None else None
            if start_state is not None:
                try:
                    work_path = args.work.resolve()
                except (OSError, RuntimeError):
                    raise Refusal("could not resolve the exploration work directory") from None
                if start_state[0].is_relative_to(work_path):
                    raise Refusal("the start state must stay outside the disposable exploration work directory")
            state_identity = start_state[1] if start_state is not None else None
            first = state_identity["request"] if state_identity is not None else 0
            start_end = first + options["start_fields"]
            if start_end > MAX_REQUESTS:
                raise Refusal("the start segment would exceed the headless request count")
            lines, start_source_digest = [], None
            if args.start_script is not None:
                try:
                    source = routes["read_bytes"](args.start_script)
                    text = source.decode("ascii")
                except (Refusal, ValueError):
                    raise Refusal("start script: could not read it as text") from None
                lines = read_script(text, start_end, first=first)
                start_source_digest = digest(source)
            image_digest = digest(data)
            recipe = recipe_for(binary, image_digest, options, lines, start_source_digest, state_identity)
            recipe_sha256 = digest(encoded_json(recipe))
            if args.resume:
                if args.work.is_symlink() or not args.work.is_dir():
                    raise Refusal("resume needs the existing work directory of a run")
                if not (args.work / "recipe.json").is_file():
                    raise Refusal("the work directory has no recipe for resume")
            else:
                try:
                    args.work.mkdir(mode=0o700)
                except OSError:
                    raise Refusal("could not create the work directory: it must be new") from None
            with work_lock(args.work) as lock_fd:
                if args.resume:
                    previous = read_json(args.work / "recipe.json", "run recipe")
                    if encoded_json(previous) != encoded_json(recipe):
                        raise Refusal("the run recipe does not match: resume requires identical inputs and tools")
                else:
                    # Publish the recipe last: once it exists, progress
                    # exists too, even if no attempt has been started.
                    initial = {"recipe_sha256": recipe_sha256, "committed": 0, "last_receipt_sha256": None}
                    atomic_write(args.work, "progress.json", manifest_bytes(initial))
                    atomic_write(args.work, "recipe.json", manifest_bytes(recipe))
                runner = Runner(binary, args.image, launch, lock_fd)
                result = explore(runner, args.work, image_digest, options, lines, recipe_sha256, start_state)
                complete = args.work / "manifest.json"
                expected = manifest_bytes(result)
                if complete.exists() or complete.is_symlink():
                    if complete.is_symlink() or not complete.is_file() or complete.read_bytes() != expected:
                        raise Refusal("the completed manifest does not match its committed attempts")
                else:
                    atomic_write(args.work, "manifest.json", expected)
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
    except RecursionError:
        parser.exit(2, "input too deeply nested\n")
    except KeyboardInterrupt:
        parser.exit(2, "run interrupted; use --resume with the same recipe\n" if args.command == "run"
                    else "interrupted\n")
    except OSError:
        # The message of the error would name a path.
        parser.exit(2, "a file of the work directory could not be read or written\n")
    print(json.dumps(result, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
