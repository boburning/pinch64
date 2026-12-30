#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Resume paired cold-boot guest comparisons in a trusted local directory.

Only exact matched cases are reusable. Use a fresh cache after changing
host dependencies, to retest a case, or to make an independent observation.
No performance, gameplay or hardware correctness claim.
"""
import argparse
import contextlib
import hashlib
import io
import json
import math
import os
from pathlib import Path
import platform
import re
import runpy
import sys
import tempfile


CHECKER = Path(__file__).with_name("bench.py")
MAX_ROM_BYTES = 252 * 1024 * 1024


def fingerprint(path):
    if not path.is_file():
        raise ValueError("expected a regular input file")
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def cartridge(path):
    """Key the raw dump but verify the reported canonical cartridge."""
    if not path.is_file():
        raise ValueError("expected a regular input file")
    with path.open("rb") as image:
        before = os.fstat(image.fileno())
        if not 0x1000 <= before.st_size <= MAX_ROM_BYTES:
            raise ValueError("invalid cartridge length")
        header = image.read(4)
        width = {b"\x80\x37\x12\x40": 1, b"\x37\x80\x40\x12": 2,
                 b"\x40\x12\x37\x80": 4}.get(header)
        if not width or before.st_size % width:
            raise ValueError("invalid cartridge byte order or length")
        # Feed both identities from the same bounded read. The header and
        # each block end on a whole swap unit, including the final block.
        raw = hashlib.sha256(header)
        canonical = raw if width == 1 else hashlib.sha256(b"\x80\x37\x12\x40")
        remaining = before.st_size - len(header)
        while remaining:
            size = min(remaining, 1024 * 1024)
            block = image.read(size)
            if len(block) != size:
                raise ValueError("cartridge length changed during read")
            raw.update(block)
            if width != 1:
                swapped = bytearray(size)
                for index in range(width):
                    swapped[index::width] = block[width - 1 - index::width]
                canonical.update(swapped)
            remaining -= size
        after = os.fstat(image.fileno())
        if image.read(1) or before.st_size != after.st_size or before.st_mtime_ns != after.st_mtime_ns:
            raise ValueError("cartridge changed during read")
    return raw.hexdigest(), canonical.hexdigest()


def check_poll(poll, start, end):
    def tick(reply):
        if not isinstance(reply, dict):
            raise ValueError("invalid controller poll")
        time, data = reply.get("guest_ticks"), reply.get("bytes")
        if (type(time) is not int or not start <= time <= end
                or not isinstance(data, list) or len(data) > 4
                or any(type(b) is not int or not 0 <= b <= 255 for b in data)):
            raise ValueError("invalid controller reply or guest tick")
        return time

    last = tick(poll)
    # Older v2 reports expose only the last reply. Keep count absent for
    # exact comparison, so the newer observations cannot be lost.
    if "count" not in poll and "first" not in poll:
        return
    count = poll.get("count")
    if (type(count) is not int or not 1 <= count < 2**64
            or ("first" in poll) != (count > 1)
            or count > 1 and tick(poll["first"]) > last):
        raise ValueError("invalid controller poll count or ordering")


def audio_frames(audio):
    if audio is None:
        return 0
    if (not isinstance(audio, dict) or audio.get("incomplete") is not False
            or not isinstance(audio.get("pcm_sha256"), str)
            or not re.fullmatch("[0-9a-f]{64}", audio["pcm_sha256"])
            or not isinstance(audio.get("segments"), list) or not audio["segments"]):
        raise ValueError("incomplete per-request audio")
    segments = audio["segments"]
    for block in [audio, *segments]:
        if (not isinstance(block, dict) or type(block.get("frames")) is not int or block["frames"] < 0
                or any(type(block.get(k)) is not int or block[k] <= 0
                       for k in ("clock_hz", "clocks_per_sample"))):
            raise ValueError("invalid audio segment")
    if (sum(s["frames"] for s in segments) != audio["frames"]
            or any(audio[k] != segments[-1][k] for k in ("clock_hz", "clocks_per_sample"))):
        raise ValueError("inconsistent audio segments")
    return audio["frames"]


def check_summary(report, image, expansion, renderer, requests):
    """Validate the boot, audio and save evidence shared by sweeps and poll replays."""
    audio = report.get("audio")
    if (report.get("cartridge_sha256") != image
            or report.get("expansion_pak") is not expansion
            or report.get("halt", True) is not None
            or report.get("renderer", True) != renderer
            or "eeprom_activity" not in report or "save" not in report
            or not isinstance(audio, dict) or audio.get("incomplete") is not False
            or type(audio.get("frames")) is not int or audio["frames"] < 0
            or not isinstance(report.get("fields"), list) or len(report["fields"]) != requests):
        raise ValueError("incomplete or unexpected cartridge observations")
    digests = [report.get("input_sha256"), report.get("state_digest"), audio.get("pcm_sha256")]
    save, eeprom = report["save"], report["eeprom_activity"]
    if save is not None:
        if (not isinstance(save, dict) or save.get("kind") not in ("eeprom", "sram", "flashram")
                or type(save.get("bytes")) is not int or save["bytes"] <= 0 or "busy" not in save
                or save.get("changed") is not (save.get("initial_sha256") != save.get("final_sha256"))):
            raise ValueError("invalid cartridge save evidence")
        digests.extend([save.get("initial_sha256"), save.get("final_sha256")])
    if save and save["kind"] == "eeprom":
        if not isinstance(eeprom, dict) or any(
                type(eeprom.get(name)) is not int or eeprom[name] < 0
                for name in ("writes_accepted", "writes_busy", "reads_busy")):
            raise ValueError("invalid EEPROM activity")
    elif eeprom is not None:
        raise ValueError("unexpected EEPROM activity")
    for digest in digests:
        if not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("missing or invalid digest")


def check_case(report, execution, image, args):
    """Narrow bench.py to complete v2 reports from the selected paths."""
    check_summary(report, image, args.expansion_pak, args.renderer, args.fields)
    rendered = False
    start = frames = 0
    for field in report["fields"]:
        if (not isinstance(field, dict) or type(field.get("ticks")) is not int or "audio" not in field
                or "scanout" not in field or not isinstance(field.get("polls"), list)
                or len(field["polls"]) != 4):
            raise ValueError("missing per-request audio, scanout or controller polls")
        for poll in field["polls"]:
            if poll is not None:
                check_poll(poll, start, field["ticks"])
        start = field["ticks"]
        frames += audio_frames(field["audio"])
        scanout = field["scanout"]
        if scanout is not None:
            if (not args.renderer or not isinstance(scanout, dict)
                    or any(type(scanout.get(k)) is not int or scanout[k] <= 0 for k in ("width", "height"))
                    or not isinstance(scanout.get("rgb_sha256"), str)
                    or not re.fullmatch("[0-9a-f]{64}", scanout["rgb_sha256"])):
                raise ValueError("unexpected or invalid scanout")
            rendered = True
    if frames != report["audio"]["frames"]:
        raise ValueError("inconsistent total audio frames")
    if args.renderer and not rendered:
        raise ValueError("no rendered output")
    if not any(field.get("outcome") == "field" for field in report["fields"]):
        raise ValueError("no VI field completed")
    rsp = execution["rsp_blocks"]
    if rsp is not None and ("issued" not in rsp or rsp["enabled"] and not rsp["issued"]["generated"]):
        raise ValueError("missing RSP issues or no generated work on the enabled arm")


def matched(path, expected):
    if path.is_symlink():
        raise ValueError("refusing a symlink as a checkpoint")
    if not path.exists():
        return False
    if not path.is_file() or path.stat().st_size != len(expected) or path.read_bytes() != expected:
        raise ValueError("invalid checkpoint, retry in a new cache directory")
    return True


def publish(path, data):
    # Exclusive publication. Interrupted writes can only leave unrecognized
    # temporary files. Never replace an existing file in the cache.
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        temp = Path(out.name)
        out.write(data)
    try:
        os.link(temp, path)
    finally:
        temp.unlink()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--cache", type=Path, required=True, metavar="DIR")
    parser.add_argument("--fields", type=int, default=120)
    parser.add_argument("--timeout", required=True, type=float, metavar="SECONDS")
    parser.add_argument("--rsp-blocks", action="append", choices=("off", "on"))
    parser.add_argument("--expansion-pak", action="store_true")
    parser.add_argument("--renderer", help="render and require this exact cartridge run renderer string")
    parser.add_argument("--input", type=Path, metavar="SCRIPT")
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("roms", nargs="+", metavar="ROM", type=Path)
    args = parser.parse_args(argv)
    if not 0 < args.fields < 2**32 or not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("expected a positive u32 field count and positive finite timeout")
    options = ["--runs", "1", "--fields", str(args.fields), "--timeout", str(args.timeout),
               "--arg=--controller-polls", "--arg=--input-digest"]
    if args.expansion_pak:
        options.append("--arg=--expansion-pak")
    if args.renderer is not None:
        if not args.renderer.strip():
            parser.error("supply the exact renderer string for a rendered comparison")
        options.append("--arg=--render")
    if args.input:
        options.extend(("--arg=--input", f"--arg={args.input.absolute()}"))
    if args.rsp_blocks and len(args.rsp_blocks) != 2:
        parser.error("supply --rsp-blocks once per arm")
    for mode in args.rsp_blocks or []:
        options.extend(("--rsp-blocks", mode))
    if not args.rsp_blocks and "PINCH64_NATIVE_RSP" in os.environ:
        parser.error("unset PINCH64_NATIVE_RSP or explicitly select both --rsp-blocks modes")

    builds = [args.base.absolute(), args.candidate.absolute()]
    sources = [Path(__file__), CHECKER, *builds]
    if args.input:
        sources.append(args.input)
    hashes = [fingerprint(path) for path in sources]
    host = (platform.system(), platform.node(), platform.release(), platform.machine(), sys.version)
    settings = sorted((k, v) for k, v in os.environ.items()
                      if k.startswith(("PINCH64_RDP_", "PARALLEL_RDP_", "GRANITE_", "VK_", "MESA_")))
    recipe = [host, hashes, options, list(map(str, builds)), args.renderer, settings]
    compare = runpy.run_path(str(CHECKER))["main"]
    args.cache.mkdir(mode=0o700, exist_ok=True)
    fresh = reused = failed = 0
    for index, rom in enumerate(args.roms, 1):
        label = f"case {index}/{len(args.roms)}"
        try:
            raw, image = cartridge(rom)
            key = hashlib.sha256(json.dumps([recipe, raw]).encode()).hexdigest()
            path = args.cache / f"{key}.ok"
            marker = f"pinch64-sweep matched {key}\n".encode()
            if matched(path, marker):
                reused += 1
                print(label, "reused match", flush=True)
                continue

            def check(report, execution):
                check_case(report, execution, image, args)

            # Timing text is neither a receipt nor an input to later runs.
            with contextlib.redirect_stdout(io.StringIO()):
                compare([*options, str(rom.absolute()), *map(str, builds)], check_report=check)
            try:
                current, _ = cartridge(rom)
            except ValueError as error:
                raise ValueError("an input changed during comparison") from error
            if current != raw or [fingerprint(p) for p in sources] != hashes:
                raise ValueError("an input changed during comparison")
            publish(path, marker)
            fresh += 1
            print(label, "matched", flush=True)
        except (OSError, ValueError, SystemExit) as error:
            failed += 1
            print(f"{label} failed: {error}", file=sys.stderr, flush=True)
    if [fingerprint(p) for p in sources] != hashes:
        raise ValueError("a shared input changed during the sweep")
    print(f"matched {fresh}, reused {reused}, failed {failed}")
    return int(failed != 0)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(str(error))
