#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Survey cartridge images unattended and write one inventory record per title.

`run` cold boots each image through `cartridge run --render` on generic input
routes until one keeps drawing, or keeps changing its picture, with audible
sound. It records the header title, revision, region and canonical SHA-256
with that outcome. `merge` adds settled records and their evidence link to a
compatibility inventory.

A pass claims the Boots level only. No gameplay, picture correctness, speed
or hardware accuracy claim. A failure can be a silent screen the routes
cannot leave.

`identify` privately compares one image to the pinned No-Intro catalog
without running a survey or changing the inventory.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import date, datetime, timezone
from functools import lru_cache
import hashlib
import json
import math
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile
import zlib


SWEEP = Path(__file__).with_name("sweep.py")
audio_frames = runpy.run_path(str(SWEEP))["audio_frames"]
ORDERS = {b"\x80\x37\x12\x40": 1, b"\x37\x80\x40\x12": 2, b"\x40\x12\x37\x80": 4}
MAX_ROM_BYTES = 252 * 1024 * 1024
REGIONS = {
    "E": "NTSC-U", "J": "NTSC-J", "P": "PAL", "A": "NTSC (A)", "C": "NTSC (C)",
    "G": "NTSC (G)", "K": "NTSC (K)", "N": "NTSC (N)", "B": "PAL-M (B)",
    **{code: f"PAL ({code})" for code in "DFHILSUWXYZ"},
}
SETTLED = ("passed", "failed")
BOARDS = {"eeprom": "EEPROM", "sram": "SRAM", "flashram": "FlashRAM"}
SAVE_BYTES = {"eeprom": (512, 2048), "sram": (32768, 98304, 131072), "flashram": (131072,)}
A, B, Z, START, UP, DOWN, LEFT, RIGHT, L, R = (
    0x8000, 0x4000, 0x2000, 0x1000, 0x0800, 0x0400, 0x0200, 0x0100, 0x0020, 0x0010)
HOLD = 6
PRIVATE_IMAGE = "Privately held retail cartridge image"
LIMITS = ("Unattended and unpaced with generic input. Picture correctness, audio quality, "
          "speed, controls, saving and gameplay remain unverified. A failure can be a "
          "silent screen these routes cannot leave.")


def read_cartridge(path):
    """Bound the read even if a file changes between the size check and read."""
    with path.open("rb") as source:
        size = os.fstat(source.fileno()).st_size
        if not 0x1000 <= size <= MAX_ROM_BYTES:
            raise ValueError("invalid cartridge length")
        data = source.read(size)
        if len(data) != size or source.read(1):
            raise ValueError("cartridge length changed during read")
    return data


def cartridge(path):
    """Read once. Checkpoints use raw SHA-256, identities use canonical SHA-256."""
    data = read_cartridge(path)
    width = ORDERS.get(data[:4])
    if not width or len(data) % width:
        raise ValueError("invalid cartridge byte order or length")
    raw = digest = hashlib.sha256(data).hexdigest()
    if width > 1:
        swapped = bytearray(len(data))
        for index in range(width):
            swapped[index::width] = data[width - 1 - index::width]
        data = bytes(swapped)
        digest = hashlib.sha256(data).hexdigest()
    return data, raw, digest


def identity(path):
    """Canonical big-endian identity and public header fields of one image."""
    data, _, digest = cartridge(path)
    return image_fields(data, digest)


def image_fields(data, digest):
    name = data[0x20:0x34].decode("shift_jis", "replace")
    name = " ".join("".join(char if char.isprintable() else " " for char in name).split())
    code = data[0x3b:0x3f]
    printable = code.decode("ascii", "replace") if all(0x20 < b < 0x7f for b in code) else None
    if not any(char.isalnum() for char in name) or "�" in name:
        name = f"Untitled image {printable or code.hex()}"
    region = REGIONS.get(chr(code[3]))
    if region is None:
        region = "Unspecified (00), NTSC default" if code[3] == 0 else f"Country code {code[3]:02X}"
    return {"sha256": digest, "title": name, "revision": str(data[0x3f]), "region": region}


def catalog():
    root = Path(__file__).resolve().parents[2]
    load_catalog = runpy.run_path(str(root / "tools/site/catalog.py"))["load_catalog"]
    return load_catalog(root)


def bad_digests(rows):
    # The DAT can flag a bad dump even when it has no SHA-256.
    return {row[key] for row in rows if row["status"] == "baddump"
            for key in ("sha256", "sha1") if row[key]}


def catalog_match(manifest, rows, data, sha256, sha1):
    """Offer a private association for review only when all available hashes agree."""
    matches = [row for row in rows if row["sha1"] == sha1 or row["sha256"] == sha256]
    if not matches:
        return None
    if len(matches) != 1:
        raise ValueError("ambiguous catalog match")
    row = matches[0]
    hashes = {
        "sha256": sha256, "sha1": sha1,
        "md5": hashlib.md5(data, usedforsecurity=False).hexdigest(),
        "crc": f"{zlib.crc32(data):08x}",
    }
    if row["size"] != str(len(data)) or any(
            row[key] and row[key] != digest for key, digest in hashes.items()):
        raise ValueError("conflicting catalog size or checksum")
    return {
        "system": manifest["system_id"], "dat_version": manifest["version"],
        "dat_sha256": manifest["sha256"],
        "archive_id": row["id"], "image_sha256": sha256,
        "result": "direct" if row["sha256"] else "candidate",
        "dump_status": row["status"] or "unmarked",
    }


def identify(args):
    manifest, rows = catalog()
    try:
        data, _, digest = cartridge(args.rom)
    except (OSError, ValueError):
        sys.exit("unreadable or invalid cartridge image")
    try:
        match = catalog_match(manifest, rows, data, digest,
                              hashlib.sha1(data, usedforsecurity=False).hexdigest())
    except ValueError as error:
        sys.exit(str(error))
    if not match:
        sys.exit("no matching cartridge in the catalog")
    print(json.dumps(match))
    return 0


def formatted_pak(serial=0x70696e63683634):
    """A new empty one-bank Controller Pak, as `new_controller_pak` in pinch64-host."""
    card = bytearray(32 * 1024)
    ident = bytearray(32)
    ident[8:16] = serial.to_bytes(8, "big")
    ident[25] = ident[26] = 1

    def checksum():
        return sum(int.from_bytes(ident[i:i + 2], "big") for i in range(0, 28, 2)) & 0xffff

    if checksum() > 0xfff2:
        ident[7] = 16
    ident[28:30] = checksum().to_bytes(2, "big")
    ident[30:32] = (0xfff2 - checksum()).to_bytes(2, "big")
    for offset in (0x20, 0x60, 0x80, 0xc0):
        card[offset:offset + 32] = ident
    for page in range(5, 128):
        card[0x100 + 2 * page:0x102 + 2 * page] = (3).to_bytes(2, "big")
    card[0x101] = (3 * 123) & 0xff
    card[0x200:0x300] = card[0x100:0x200]
    return bytes(card)


def windows(fields):
    """Request counts for the input start, the final picture window and a field gap."""
    return min(600, fields // 6), min(600, fields // 6), min(120, max(2, fields // 30))


def script(presses, fields):
    """Hold each `(field, buttons, x, y)` press briefly, then return to rest."""
    lines = ["0 0x0000 0 0"]
    for field, buttons, x, y in presses:
        if field + HOLD < fields:
            lines += [f"{field} 0x{buttons:04x} {x} {y}", f"{field + HOLD} 0x0000 0 0"]
    return "\n".join(lines) + "\n"


def start_a(fields):
    first = windows(fields)[0]
    presses = []
    for field in range(first, fields, 90):
        presses += [(field, START, 0, 0), (field + 45, A, 0, 0)]
    return script(presses, fields)


def varied(fields):
    first = windows(fields)[0]
    moves = [(START, 0, 0), (DOWN, 0, 0), (RIGHT, 0, 0), (LEFT, 0, 0), (UP, 0, 0), (0, 0, -80),
             (0, 80, 0), (0, -80, 0), (Z, 0, 0), (R, 0, 0), (L, 0, 0), (B, 0, 0)]
    presses = []
    for index, field in enumerate(range(first, fields, 60)):
        presses += [(field, *moves[index % len(moves)]), (field + 30, A, 0, 0)]
    return script(presses, fields)


ROUTES = (
    ("start-a", start_a, False,
     "Port 1 rests, then presses Start every 90 requests and A 45 requests after each Start. No Pak."),
    ("varied-pak", varied, True,
     "Port 1 holds an empty formatted Controller Pak and alternates Start, D-pad, stick, "
     "Z, R, L and B presses with A every 30 requests."),
)


# Only stops attributable to the guest in cartridge run v2. New kinds,
# renderer failures and other operational stops need investigation.
GUEST_STOPS = {
    "unsupported_instruction", "rsp_unsupported_instruction", "unsupported_address",
    "address_error", "tlb_shutdown", "stalled_address_error_delivered",
    "stalled_watchpoint_delivered", "stalled_arithmetic_overflow_delivered",
    "stalled_interrupt_delivered", "stalled_cop0_unusable_delivered",
    "stalled_cop1_unusable_delivered", "stalled_cop2_unusable_delivered",
    "stalled_floating_point_exception_delivered", "stalled_software_exception_delivered",
    "stalled_reserved_instruction_delivered", "stalled_tlb_fault_delivered",
}


def count(value, maximum=2**64 - 1):
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError("invalid count")
    return value


def digest(value):
    if not re.fullmatch("[0-9a-f]{64}", value):
        raise ValueError("invalid SHA-256")
    return value


def check_launch(report, card):
    """Match the cold boot, erased cartridge save and four controller ports."""
    if any(key in report for key in ("state", "cheats", "patches", "disk_drive", "pak_changes",
                                     "voice_unit", "mouse", "snap_station")):
        raise ValueError("unexpected launch options")
    save = report["save"]
    if save is not None:
        size = count(save["bytes"])
        if (size not in SAVE_BYTES[save["kind"]]
                or save["initial_sha256"] != hashlib.sha256(b"\xff" * size).hexdigest()):
            raise ValueError("unexpected save board or contents")
    ports = report.get("paks", [None] * 4)
    if not isinstance(ports, list) or ports[1:] != [None] * 3:
        raise ValueError("unexpected controller ports")
    first = ports[0]
    if card is None:
        if first is not None:
            raise ValueError("unexpected Pak")
    elif first["kind"] != "controller" or first["initial_sha256"] != hashlib.sha256(card).hexdigest():
        raise ValueError("unexpected Controller Pak")


def check_request(report, args, script, card):
    """Check the parts of the run contract this survey actually requested."""
    if (report["format"] != "pinch64-cartridge-run" or count(report["version"]) != 2
            or report["renderer"] != args.renderer or report["expansion_pak"] is not args.expansion_pak
            or count(report["requested_fields"]) != args.fields or report["input"]["source"] != "script"
            or report["input"]["script_sha256"] != hashlib.sha256(script).hexdigest()
            or report.get("engine", "reference") != "reference"
            or count(report.get("render_scale", 1)) != 1
            or report.get("vi_gamma_dither", True) is not True
            or report.get("draws_discarded", False) is not False):
        raise ValueError("unexpected run or renderer")
    check_launch(report, card)
    # No resets, restores or engine changes on these cold-boot routes.
    timing = report["timing"]
    boot, = timing["effective"]
    if (report["timing_contract"] != "exact" or count(timing["schema"]) != 1
            or boot["event"] != "boot" or count(boot["request"]) or count(boot["ticks"])):
        raise ValueError("unexpected timing history")
    for profile in (timing["requested"], boot["profile"]):
        if profile["name"] != "exact" or count(profile["version"]) != 1 or profile["costs"] != {}:
            raise ValueError("unexpected timing profile")


# The writer drains the core capture once per request. AI retains at most
# MAX_DMA_BYTES (0x3fff8) of stereo s16 samples across all batches.
SILENCE = memoryview(bytes(0x3fff8))


@lru_cache(maxsize=128)
def silent_digest(frames):
    return hashlib.sha256(SILENCE[:4 * count(frames, len(SILENCE) // 4)]).hexdigest()


def picture(row):
    """Return an undithered scanout digest, or None for a blank or noisy field."""
    scanout = row["scanout"]
    if row["outcome"] != "field":
        if scanout is not None or "vi_memory" in row:
            raise ValueError("picture without a field")
        return None
    vi = row["vi_memory"]
    registers = vi["registers"]
    if (not isinstance(registers, list) or len(registers) != 14
            or not all(re.fullmatch("0x[0-9A-Fa-f]{8}", word) for word in registers)
            or vi["physical"] != registers[1] or count(vi["length"]) != 4):
        raise ValueError("invalid VI probe")
    if vi["sha256"] is not None:
        digest(vi["sha256"])
    if scanout is None:
        return None
    if (scanout["capture_stage"] != "renderer_scanout"
            or not count(scanout["width"]) or not count(scanout["height"])):
        raise ValueError("unexpected scanout")
    rgb = digest(scanout["rgb_sha256"])
    # VI gamma dither adds fresh noise even to a frozen picture.
    return None if int(registers[0], 16) & 4 else rgb


def drew(row):
    """Whether the renderer accepted any RDP draw during this request."""
    draws = row["rdp_draws"]
    if not isinstance(draws["targets"], list) or len(draws["targets"]) > 16:
        raise ValueError("unexpected RDP targets")
    return bool(sum(count(target[kind]) for target in draws["targets"]
                    for kind in ("triangles", "texture_rectangles", "fill_rectangles"))
                + count(draws["unassigned"]) + count(draws["omitted"]))


def classify(report, fields):
    """Return `(passed, first failing boundary or summary)` for one complete report."""
    rows = report.get("fields")
    if not isinstance(rows, list) or not rows or len(rows) > fields:
        raise ValueError("missing field reports")
    halt = report["halt"]
    first, tail, gap = windows(fields)
    lit, clean, drawn, audible, streak, longest = False, [], [], [], 0, 0
    total = ticks = batches = 0
    last_pcm = None
    silence = hashlib.sha256()
    for index, row in enumerate(rows):
        final_halt = halt is not None and index == len(rows) - 1
        outcomes = ("halted",) if final_halt else ("field", "no_field")
        if (count(row["index"]) != index + 1 or row["outcome"] not in outcomes
                or count(row["ticks"]) < ticks):
            raise ValueError("unexpected field sequence")
        ticks = row["ticks"]
        clean.append(picture(row))
        lit = lit or row["scanout"] is not None
        drawn.append(drew(row))
        if row["audio"] is None:
            audible.append(False)
        else:
            # The sweep reader checks complete segments, their clock rates
            # and their sum before the frame count can select a silence hash.
            frames = audio_frames(row["audio"])
            if not frames:
                raise ValueError("empty audio batch")
            total += frames
            batches += 1
            last_pcm = row["audio"]["pcm_sha256"]
            audible.append(last_pcm != silent_digest(frames))
            silence.update(SILENCE[:4 * frames])
        streak = streak + 1 if index >= first and row["outcome"] != "field" else 0
        longest = max(longest, streak)
    audio = report["audio"]
    pcm = digest(audio["pcm_sha256"])
    if (audio["incomplete"] is not False or count(audio["frames"]) != total
            or (pcm != silence.hexdigest()) != any(audible) or batches == 1 and pcm != last_pcm):
        raise ValueError("inconsistent audio summary")
    if halt is not None:
        if (halt["kind"] not in GUEST_STOPS or count(halt["ticks"]) != ticks
                or not re.fullmatch("0x[0-9A-Fa-f]{16}", halt["pc"])
                or halt["detail"] is not None and not isinstance(halt["detail"], str)):
            raise ValueError("unconfirmed guest halt")
        return False, f"Halted at request {len(rows)}: {halt['kind']} at PC {halt['pc']}."
    if len(rows) != fields:
        raise ValueError("incomplete run without a halt")
    if not lit:
        return False, "No picture was scanned out."
    if longest >= gap:
        return False, f"{longest} consecutive requests without a field after input began."
    draws, pictures = sum(drawn[-tail:]), len({digest for digest in clean[-tail:] if digest})
    activity = (f"RDP draws in {draws} of the last {tail} requests and {pictures} distinct "
                "pictures there without VI gamma dither")
    # A still interlaced picture alternates between two scanouts, so two prove nothing.
    if draws < 2 and pictures < 3:
        return False, f"No continued activity: {activity}."
    heard = sum(audible[fields // 2:])
    if not heard:
        return False, (f"{activity}, but all audio in the second half was zero "
                       f"({sum(audible)} audible requests earlier).")
    return True, (f"{activity}. {sum(audible)} of {fields} requests had non-zero audio, "
                  f"{heard} of them in the second half.")


def attempt(args, rom, work, route, expected):
    name, build, pak, _ = route
    source = work / f"{name}.script"
    script = build(args.fields).encode("ascii")
    source.write_bytes(script)
    command = [str(args.executable), "cartridge", "run", "--render", "--format", "json",
               "--fields", str(args.fields), "--rdp-draws", "--vi-memory", "4",
               "--input", str(source)]
    if args.expansion_pak:
        command.append("--expansion-pak")
    contents = formatted_pak() if pak else None
    if contents is not None:
        card = work / f"{name}.pak"
        card.write_bytes(contents)
        command += ["--controller-pak", str(card)]
    try:
        result = subprocess.run([*command, str(rom)], capture_output=True, timeout=args.timeout)
    except subprocess.TimeoutExpired:
        return "timed out", f"No report within {args.timeout:g} s.", None
    try:
        report = json.loads(result.stdout)
    except (ValueError, RecursionError):
        report = None
    # A different cartridge invalidates the whole case, even if a later
    # route would pass or the mismatched report is otherwise unusable.
    if (isinstance(report, dict) and report.get("format") == "pinch64-cartridge-run"
            and report.get("cartridge_sha256") != expected):
        raise ValueError("the report names another cartridge")
    try:
        if report["format"] == "pinch64-cartridge-startup":
            if (result.returncode != 1 or count(report["version"]) != 1 or report["stage"] != "boot"
                    or report["outcome"] != "error" or count(report["requests_attempted"]) != 0):
                raise ValueError("unconfirmed boot refusal")
            return "failed", "The image was refused at boot before any request.", None
        check_request(report, args, script, contents)
        passed, detail = classify(report, args.fields)
        # The headless CLI can print a complete report before reporting a failed
        # observation on stderr. A reported guest halt has an expected nonzero exit.
        # So does a field whose VI origin leaves RDRAM: the CLI fails the run for its
        # missing digest, but only the registers are used here. Excuse that alone.
        # The renderer also logs to stderr, so match the CLI's own problem lines.
        halted = report["halt"] is not None
        unprobed = next(((index, row["vi_memory"]) for index, row
                         in enumerate(report["fields"], 1)
                         if row.get("vi_memory", {}).get("sha256", "") is None), None)
        problem = None
        if unprobed:
            index, vi = unprobed
            problem = (f"--vi-memory: field {index} at {vi['physical']}+{vi['length']:#x} "
                       "is not observable guest memory")
        elif halted and all("vi_memory" not in row for row in report["fields"]):
            problem = "--vi-memory: no VI field started"
        lines = result.stderr.decode("utf-8", "replace").splitlines()
        if (any(line.startswith("--") and line != problem for line in lines)
                or unprobed and problem not in lines):
            raise ValueError("unexpected observation failure")
        if result.returncode != int(halted or unprobed is not None):
            raise ValueError("unexpected exit status for report")
        if unprobed and not halted:
            detail += f" VI origin {vi['physical']} left RDRAM at request {index}."
    except (ValueError, TypeError, KeyError, AttributeError, IndexError):
        return "harness error", f"No usable report (exit status {result.returncode}).", None
    return ("passed" if passed else "failed"), detail, report


def survey(args, rom, game):
    """One inventory revision entry for an image, or raise for an unreadable one."""
    report = None
    tried = []
    with tempfile.TemporaryDirectory() as work:
        for route in ROUTES:
            outcome, detail, attempt_report = attempt(args, rom, Path(work), route, game["sha256"])
            tried.append((route, outcome, detail))
            report = attempt_report or report
            if outcome == "passed":
                break
    save = report.get("save") if report else None
    board = None
    if save:
        size = save["bytes"]
        board = (f"{BOARDS[save['kind']]} {size * 8 // 1024} Kibit" if save["kind"] == "eeprom"
                 else f"{BOARDS[save['kind']]} {size // 1024} KiB")
    route, outcome, detail = tried[-1]
    # Any passing route establishes Boots. A negative needs every route.
    if outcome == "failed":
        outcome = next((o for _, o, _ in tried if o not in SETTLED), outcome)
    earlier = "".join(f" Route {r[0]} first ended {o}: {d}" for r, o, d in tried[:-1])
    _, tail, _ = windows(args.fields)
    observation = {
        "id": f"survey-{game['sha256'][:12]}-{args.build[:7]}-{8 if args.expansion_pak else 4}mib",
        "origin": "project",
        "tested_at": args.date,
        "build": args.build,
        "host": f"{args.host}; renderer {args.renderer}",
        "adapter": "headless rdp",
        "cpu": "reference",
        "rdram_mib": 8 if args.expansion_pak else 4,
        "setup": f"Cold boot with an erased save. Route {route[0]}: {route[3]} Other ports empty.",
        "scenario": (f"Unattended survey of {args.fields} field requests. Pass: RDP draws in two "
                     f"of the last {tail} requests, or three pictures there without VI gamma "
                     "dither, and non-zero audio in the second half."),
        "level": "Boots" if outcome == "passed" else None,
        "outcome": outcome,
        "result": detail + earlier,
        "limits": LIMITS,
        "evidence": [],
    }
    return {"title": game["title"], "revision": game["revision"], "region": game["region"],
            "image": PRIVATE_IMAGE, "sha256": game["sha256"], "save_board": board,
            "observations": [observation]}


def fingerprint(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def publish(path, data):
    """Write a new file completely or not at all. Never replace one."""
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        temp = Path(out.name)
        out.write(data)
    try:
        os.link(temp, path)
    finally:
        temp.unlink()


def encoded(value):
    return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode()


def run(args):
    if not 60 <= args.fields < 2**32 or not math.isfinite(args.timeout) or args.timeout <= 0:
        sys.exit("expected at least 60 fields and a positive finite timeout")
    if not re.fullmatch("[0-9a-f]{40}", args.build) or not args.host.strip() or not args.renderer.strip():
        sys.exit("supply the exact build commit, a host description and the renderer string")
    if any(name.startswith("PINCH64_") for name in os.environ):
        sys.exit("unset PINCH64_ variables: records describe the default settings")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", args.date):
        sys.exit("--date must be YYYY-MM-DD")
    date.fromisoformat(args.date)
    if args.out.exists():
        sys.exit("--out must name a new file")
    args.executable = args.executable.absolute()
    sources = [Path(__file__), SWEEP, args.executable]
    hashes = [fingerprint(path) for path in sources]
    # The date stays out of the key, so a resumed survey keeps each record's own test date.
    recipe = [hashes, args.fields, args.expansion_pak, args.renderer, args.build, args.host]
    args.cache.mkdir(mode=0o700, exist_ok=True)
    manifest, rows = catalog()
    bad = bad_digests(rows)

    def case(rom):
        # Recheck the actual bytes on cache hits too. A newer DAT can flag a bad dump.
        data, raw, digest = cartridge(rom)
        sha1 = hashlib.sha1(data, usedforsecurity=False).hexdigest()
        if digest in bad or sha1 in bad:
            raise ValueError("known bad dump, use identify for diagnostics")
        match = catalog_match(manifest, rows, data, digest, sha1) if args.matches else None
        game = image_fields(data, digest)
        del data
        key = hashlib.sha256(json.dumps([recipe, raw]).encode()).hexdigest()
        path = args.cache / f"{key}.json"
        if path.is_symlink():
            raise ValueError("refusing a symlink as a checkpoint")
        if path.exists():
            try:
                revision = json.loads(path.read_bytes())
                settled = revision["sha256"] == digest and revision["observations"][0]["outcome"] in SETTLED
            except (ValueError, KeyError, TypeError, IndexError):
                settled = False
            if not settled:
                raise ValueError(f"damaged checkpoint {path.name}")
            return revision, True, sha1, match
        revision = survey(args, rom, game)
        if hashlib.sha256(read_cartridge(rom)).hexdigest() != raw:
            raise ValueError("the image changed during its run")
        # A timeout or unusable report can be the host's fault, so the next run tries again.
        if revision["observations"][0]["outcome"] in SETTLED:
            try:
                publish(path, encoded(revision))
            except FileExistsError:
                pass  # A byte-identical file in another job finished first.
        return revision, False, sha1, match

    def guarded(rom):
        try:
            return case(rom)
        except (OSError, ValueError, KeyError, TypeError, IndexError) as error:
            return error, False, None, None

    revisions, skipped, sha1s, matches = {}, 0, {}, {}
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for index, (result, reused, sha1, match) in enumerate(pool.map(guarded, args.roms), 1):
            label = f"case {index}/{len(args.roms)}"
            if isinstance(result, Exception):
                skipped += 1
                # An operating system error names the file. Keep image names out of logs.
                reason = type(result).__name__ if isinstance(result, OSError) else result
                print(f"{label} not surveyed: {reason}", file=sys.stderr, flush=True)
                continue
            outcome = result["observations"][0]["outcome"]
            print(label, outcome, "(reused)" if reused else "", flush=True)
            revisions.setdefault(result["sha256"], result)
            sha1s[result["sha256"]] = sha1
            if match:
                matches[result["sha256"]] = match
    if [fingerprint(path) for path in sources] != hashes:
        sys.exit("a shared input changed during the survey")
    ordered = sorted(revisions.values(), key=lambda r: (r["title"].lower(), r["region"], r["revision"]))
    # Keep private reconciliation data outside revisions so merge never copies it.
    fragment = {"version": 1, "revisions": ordered, "survey_sha1": sha1s}
    if args.matches:
        fragment["catalog_matches"] = list(matches.values())
    publish(args.out, encoded(fragment))
    counts = {}
    for revision in ordered:
        outcome = revision["observations"][0]["outcome"]
        counts[outcome] = counts.get(outcome, 0) + 1
    print(", ".join(f"{count} {outcome}" for outcome, count in sorted(counts.items())) or "no records",
          f"; {skipped} not surveyed")
    return int(skipped != 0)


def merge(args):
    """Add surveyed records to an inventory. Images match by SHA-256 only."""
    if any(not url.startswith("https://") for url in args.evidence):
        sys.exit("evidence must be https URLs")
    inventory = json.loads(args.inventory.read_bytes())
    fragment = json.loads(args.records.read_bytes())
    if inventory.get("version") != 1 or fragment.get("version") != 1:
        sys.exit("both files must be version 1 inventories")
    _, rows = catalog()
    bad = bad_digests(rows)
    sha1s = fragment.get("survey_sha1")
    if "survey_sha1" in fragment and not isinstance(sha1s, dict):
        sys.exit("invalid survey SHA-1 data. Inventory unchanged.")
    by_digest = {r["sha256"]: r for r in inventory["revisions"] if r.get("sha256")}
    known = {o["id"]: (r.get("sha256"), o)
             for r in inventory["revisions"] for o in r["observations"]}
    added = entries = unsettled = 0
    for revision in fragment["revisions"]:
        digest = revision["sha256"]
        sha1 = sha1s.get(digest) if sha1s is not None else None
        if sha1s is not None and (not isinstance(sha1, str) or not re.fullmatch("[0-9a-f]{40}", sha1)):
            sys.exit("incomplete survey SHA-1 data. Inventory unchanged.")
        if digest in bad or sha1 in bad:
            sys.exit("known bad dump in survey records. Inventory unchanged.")
        # A timeout or unusable report is the host's to retry, so it is not published.
        fresh = []
        for observation in revision["observations"]:
            if observation["outcome"] not in SETTLED:
                unsettled += 1
                continue
            record = {**observation, "evidence": observation["evidence"] or args.evidence}
            identifier = record["id"]
            entry = (revision["sha256"], record)
            if identifier in known:
                if known[identifier] != entry:
                    sys.exit(f"conflicting observation ID {identifier}. Inventory unchanged.")
                continue
            known[identifier] = entry
            fresh.append(record)
        added += len(fresh)
        target = by_digest.get(revision["sha256"])
        if target is not None:
            target["observations"] += fresh
        elif fresh:
            inventory["revisions"].append({**revision, "observations": fresh})
            by_digest[revision["sha256"]] = inventory["revisions"][-1]
            entries += 1
    if added:
        with tempfile.NamedTemporaryFile(dir=args.inventory.parent, delete=False) as out:
            temp = Path(out.name)
            out.write(encoded(inventory))
        try:
            temp.chmod(args.inventory.stat().st_mode & 0o777)
            os.replace(temp, args.inventory)
        finally:
            temp.unlink(missing_ok=True)
    print(f"added {added} observations and {entries} revision entries; "
          f"left out {unsettled} unsettled")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    identify_parser = commands.add_parser("identify", allow_abbrev=False)
    identify_parser.add_argument("rom", type=Path, metavar="IMAGE")
    identify_parser.set_defaults(action=identify)
    survey_parser = commands.add_parser("run", allow_abbrev=False)
    survey_parser.add_argument("--cache", type=Path, required=True, metavar="DIR")
    survey_parser.add_argument("--out", type=Path, required=True, metavar="FILE")
    survey_parser.add_argument("--build", required=True, metavar="COMMIT")
    survey_parser.add_argument("--host", required=True, metavar="TEXT")
    survey_parser.add_argument("--renderer", required=True, metavar="TEXT")
    survey_parser.add_argument("--timeout", required=True, type=float, metavar="SECONDS")
    survey_parser.add_argument("--fields", type=int, default=3600)
    survey_parser.add_argument("--jobs", type=int, default=1, choices=range(1, 33), metavar="N")
    survey_parser.add_argument("--expansion-pak", action="store_true")
    survey_parser.add_argument("--matches", action="store_true",
                               help="include private verified checksum matches in the local report")
    survey_parser.add_argument("--date", default=datetime.now(timezone.utc).date().isoformat())
    survey_parser.add_argument("executable", type=Path)
    survey_parser.add_argument("roms", nargs="+", metavar="ROM", type=Path)
    survey_parser.set_defaults(action=run)
    merge_parser = commands.add_parser("merge", allow_abbrev=False)
    merge_parser.add_argument("inventory", type=Path)
    merge_parser.add_argument("--evidence", action="append", required=True, metavar="URL")
    merge_parser.add_argument("records", type=Path)
    merge_parser.set_defaults(action=merge)
    args = parser.parse_args(argv)
    return args.action(args)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"{type(error).__name__}: {error}")
