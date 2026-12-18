# SPDX-License-Identifier: GPL-3.0-or-later
"""Run bounded cold-boot poll scripts and check complete headless evidence."""
import hashlib
import json
from pathlib import Path
import re
import runpy
import struct
import subprocess
import time
from typing import NamedTuple, Optional


sweep = runpy.run_path(str(Path(__file__).with_name("sweep.py")))
LIMIT = 2048
NEUTRAL = bytes(4)


class Boot(NamedTuple):
    game: str
    save: Optional[tuple]
    expansion: bool = False


class Expected(NamedTuple):
    """Zero-based first changed read and scanout, then reads per arm."""
    request: int
    scanout: int
    positive: int
    control: int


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


def observations(report, boot):
    """Return all observable port-one replies, grouped by request."""
    save, fields = report.get("save"), report.get("fields")
    count = report.get("requested_fields")
    if (report.get("format") != "pinch64-cartridge-run" or report.get("version") != 2
            or report.get("cartridge_sha256") != boot.game
            or type(report.get("expansion_pak")) is not bool
            or not isinstance(report.get("renderer"), str) or not report["renderer"]
            or any(k in report for k in ("paks", "sd_card", "roundtrip", "buffered_eeprom", "is_viewer"))
            or "save" not in report or (boot.save is None) != (save is None)):
        raise ValueError("unexpected game, renderer, save or accessories")
    if boot.save:
        kind, size = boot.save
        if (not isinstance(save, dict) or save.get("kind") != kind or save.get("bytes") != size
                or save.get("initial_sha256") != digest(b"\xff" * size)):
            raise ValueError(f"expected erased {size}-byte {kind}")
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
                sweep["check_poll"](poll, previous, field["ticks"])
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


def script(states, game, expansion):
    lines = [f"program {game}", "start boot" + (" expansion-pak" if expansion else "")]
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


def read_report(path):
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError("ambiguous duplicate report key")
        return obj

    report = json.loads(read(path, 16 * 1024 * 1024), object_pairs_hook=unique)
    if not isinstance(report, dict):
        raise ValueError("expected a headless report")
    return report


def load_run(path, boot):
    report = read_report(path)
    return report, observations(report, boot)


def poll_script(samples, boot):
    return b"poll-input-v1\n" + script(samples, boot.game, boot.expansion)


def delivered(report, replies, samples, boot, markers):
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
            if n in markers:
                positions[markers[n]] = i
            raw.extend(data)
            last = tick
    consumed = len(raw) // 4
    source = dict(source="poll_script", script_sha256=digest(poll_script(samples, boot)),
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


def check_control(positive, control, changed, scanout=None):
    compare_fields(positive, control, changed)
    a, b = (r["fields"][changed]["polls"][0] for r in (positive, control))
    if (not a or not b or a["count"] != 1 or b["count"] != 1
            or a["guest_ticks"] != b["guest_ticks"] or a["bytes"] == b["bytes"]):
        raise ValueError(f"request {changed}: need matched timing and different replies")
    if scanout is not None:
        # After the changed read, compare just the onset of the visual change.
        for i in range(changed, scanout + 1):
            x, y = (renderer_scanout(r["fields"][i], f"request {i}") for r in (positive, control))
            if i < scanout and x != y:
                raise ValueError(f"request {i}: scanout changed before {scanout}")
            if i == scanout and x["rgb_sha256"] == y["rgb_sha256"]:
                raise ValueError(f"request {i}: expected a changed scanout")
    a, b = (r["fields"][-1]["scanout"] for r in (positive, control))
    if a["rgb_sha256"] == b["rgb_sha256"]:
        raise ValueError("identical final scanouts, inconclusive control")


def private_directory(dest):
    if (dest.is_relative_to(Path(__file__).resolve().parents[2])
            or any((p / ".git").exists() for p in (dest, *dest.parents))):
        raise ValueError("keep inputs and results outside the checkout")
    dest.mkdir(mode=0o700)


def compare_runs(a, b, requests):
    compare_fields(a, b, requests)
    for key in ("input", "input_sha256", "state_digest", "audio", "save", "eeprom_activity", "memory"):
        if (key in a) != (key in b) or a.get(key) != b.get(key):
            raise ValueError(f"changed {key}")


def execute(exe, rom, dest, script_path, label, requests, expansion, timeout):
    path = dest / f"{label}.json"
    image = dest / f"{label}.ppm"
    command = [exe, "cartridge", "run", "--render", "--fields", str(requests),
               "--format", "json", "--poll-input", script_path, "--scanout", image]
    if expansion:
        command.append("--expansion-pak")
    start = time.monotonic()
    with path.open("xb") as out, (dest / f"{label}.log").open("xb") as err:
        try:
            status = subprocess.run([*command, rom], stdout=out, stderr=err, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            raise ValueError(f"{label}: exceeded {timeout} seconds") from None
    if status:
        if path.stat().st_size:
            refused = read_report(path).get("input")
            if isinstance(refused, dict) and refused.get("error"):
                raise ValueError(f"{label}: {refused['error']}")
        raise ValueError(f"{label}: exit {status}, inspect {label}.log and JSON input.error")
    return time.monotonic() - start


def run(paths, boot, requests, samples, control, *, baseline, expected=None, markers=None,
        minimum=1, repeats=0, timeout=480):
    """A pilot can stop after one run or pair. Repeat both arms of a new regression."""
    exe, rom, dest = (p.resolve() for p in paths)
    private_directory(dest)
    sequences = {"positive": samples}
    markers = dict(markers or {})
    if control is not None:
        sequences["control"] = control
        changed = next((i for i, (x, y) in enumerate(zip(samples, control)) if x != y), None)
        if changed is None or len(samples) != len(control):
            raise ValueError("need an isolated control of equal length")
        marker = markers.setdefault(changed, "changed_request")

    for name, sequence in sequences.items():
        content = poll_script(sequence, boot)
        if baseline and read(baseline / f"{name}.poll", 65536) != content:
            raise ValueError(f"{name}: changed frozen inputs")
        (dest / f"{name}.poll").write_bytes(content)

    def load(path):
        report, replies = load_run(path, boot)
        sweep["check_summary"](report, boot.game, boot.expansion, report["renderer"], requests)
        if report.get("save_written") is not False:
            raise ValueError("unexpected or missing save export status")
        # Cold boot can start with explicitly blank VI fields. These are
        # observations to compare, never a usable final or changed image.
        blank = dict(capture_stage="renderer_scanout", width=0, height=0, rgb_sha256=digest(b""))
        frames = 0
        for i, field in enumerate(report["fields"]):
            if "audio" not in field or "scanout" not in field:
                raise ValueError(f"request {i}: missing audio or scanout record")
            frames += sweep["audio_frames"](field["audio"])
            if field["outcome"] == "no_field":
                if field["scanout"] is not None:
                    raise ValueError(f"request {i}: scanout without a field")
            elif field["scanout"] != blank:
                renderer_scanout(field, f"request {i}")
        if frames != report["audio"]["frames"]:
            raise ValueError("inconsistent total audio frames")
        return report, replies

    summary, originals = {}, {}
    runs = [(name, name) for name in sequences]
    runs.extend([("repeat", "positive"), ("control-repeat", "control")][:repeats])
    for label, name in runs:
        elapsed = execute(exe, rom, dest, dest / f"{name}.poll", label, requests,
                          boot.expansion, timeout)
        start = time.monotonic()
        report, replies = load(dest / f"{label}.json")
        if baseline:
            frozen, _ = load(baseline / f"{name}.json")
            compare_runs(frozen, report, requests)
        result = delivered(report, replies, sequences[name], boot, markers)
        reads = result["samples"]
        if reads < minimum:
            raise ValueError(f"{label}: only {reads} reads, need at least {minimum}")
        if control is not None and marker not in result:
            raise ValueError(f"{label}: {reads} reads, never reached changed sample {changed}")
        if expected:
            if result[marker] != expected.request:
                raise ValueError(f"{label}: expected sample {changed} at request {expected.request}, "
                                 f"observed {result[marker]}")
            count = expected.positive if name == "positive" else expected.control
            if reads != count:
                raise ValueError(f"{label}: expected {count} reads, observed {reads}")
        result["seconds"] = round(elapsed, 3)
        result["rgb_sha256"] = final_image(report, dest / f"{label}.ppm")
        if name in originals:
            compare_runs(originals[name], report, requests)
        elif name == "control":
            check_control(originals["positive"], report, summary["positive"][marker],
                          expected.scanout if expected else None)
        originals.setdefault(name, report)
        result["verification_seconds"] = round(time.monotonic() - start, 3)
        summary[label] = result
    return summary
