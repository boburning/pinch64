#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Inspect a local M64 or single-member TASVideos ZIP. Replay only a pinned prefix.

Acquisition and private scene inspection are separate. See tools/bench/README.md.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import runpy
import stat
import struct
import time
from types import SimpleNamespace
import zipfile
import zlib


replay = SimpleNamespace(**runpy.run_path(str(Path(__file__).with_name("poll_replay.py"))))
MAX_SIZE = 4 * 1024 * 1024
HEADER = 1024
PLUGINS = (b"TAS Input Plugin 0.6", b"N-Rage\x60s Direct-Input8 1.60")
SAVES = {"none": None, "eeprom4": ("eeprom", 512), "eeprom16": ("eeprom", 2048),
         "sram": ("sram", 32768), "flashram": ("flashram", 131072)}
# Only independently reproduced cases. See the runner guide for provenance and scenes.
CASES = {
    "raceway": ("40fd500d9a6f95746ee418367d5be1ecd41ca9062cca0af1763e84f4fd2b44bb",
                "0413", "eeprom4", 2434, ("B", 260, 266), replay.Expected(1053, 1062, 951, 951)),
    "wetrix": ("31b6d263851701d8b3b1da7e76cfd915cd91c53c6848bb191b710aa5af2bdc3e",
               "0843", "none", 1280, ("X", 425, 435), replay.Expected(612, 618, 703, 699)),
    "smash": ("6549dd15fd6e13319d04ddbc3770746e3ed0af92963b32bcd3490607415e52e2",
              "0722", "sram", 1100, ("A", 990, 990), replay.Expected(1002, 1003, 1088, 1088)),
}


def unpack(data):
    """Accept just a flat ZIP like the submission downloads. Never extract paths."""
    if data.startswith(b"M64\x1a"):
        return data, {}
    # Bound central-directory work before asking zipfile to enumerate members.
    if len(data) < 98 or not data.startswith(b"PK\x03\x04"):
        raise ValueError("expected M64 or single-file ZIP")
    sig, disk, first, entries, total, size, offset, comment = struct.unpack_from("<4s4H2IH", data, -22)
    if ((sig, disk, first, entries, total, comment) != (b"PK\x05\x06", 0, 0, 1, 1, 0)
            or size > 4096 or offset + size != len(data) - 22):
        raise ValueError("expected one ZIP member without comments")
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        member, = archive.infolist()
        name = member.orig_filename
        if (name != member.filename or not name.lower().endswith(".m64")
                or not name.isprintable() or any(c in name for c in "/\\:")
                or stat.S_IFMT(member.external_attr >> 16) not in (0, stat.S_IFREG)
                or member.external_attr & 16 or member.header_offset or member.flag_bits & ~0x800
                or member.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                or not HEADER <= member.file_size <= MAX_SIZE):
            raise ValueError("unsupported ZIP member, flags, compression or size")
        # Require matching local and central headers. No ZIP64, descriptors or extra payloads.
        flags, method, _, _, crc, length, actual, n, extra = struct.unpack_from("<4H3I2H", data, 6)
        start = 30 + n
        if (extra or member.extra or member.comment or size != 46 + n or start + length != offset
                or (flags, method, crc, length, actual) != (member.flag_bits, member.compress_type,
                                                          member.CRC, member.compress_size,
                                                          member.file_size)):
            raise ValueError("inconsistent ZIP headers")
        with archive.open(member):  # Also checks the original local filename.
            pass
    raw = data[start:offset]
    if method == zipfile.ZIP_DEFLATED:
        # ZipExtFile can stop at the advertised length even if there is more output.
        stream = zlib.decompressobj(-15)
        raw = stream.decompress(raw, actual + 1)
        if not stream.eof or stream.unused_data:
            raise ValueError("incomplete or overlong deflate stream")
    if len(raw) != actual or zlib.crc32(raw) != crc:
        raise ValueError("ZIP member length or CRC mismatch")
    return raw, dict(zip_sha256=replay.digest(data), member=name)


def text(data):
    return data.partition(b"\0")[0].strip()


def inspect(path, pin=None):
    data, info = unpack(replay.read(path, MAX_SIZE))
    sha = replay.digest(data)
    if pin is not None and sha != pin:
        raise ValueError("wrong whole M64 SHA-256")
    if len(data) < HEADER or data[:8] != b"M64\x1a\x03\0\0\0":
        raise ValueError("expected M64 version 3")
    rate, controllers, reserved, count, start, flags = struct.unpack_from("<BBHIII", data, 20)
    if (rate != 60 or controllers != 1 or start != 2 or flags != 1 or reserved
            or any(data[36:196]) or any(data[234:290])):
        raise ValueError("need 60 Hz power-on, port one only, no Pak or extensions")
    plugin = text(data[418:482])
    if plugin not in PLUGINS:
        raise ValueError(f"unverified input plugin {plugin!r}")
    tail = len(data) - HEADER - 4 * count
    if not count or tail < 0 or tail % 4:
        raise ValueError("invalid declared sample count or partial word")
    prefix = data[HEADER:HEADER + 4 * min(count, replay.LIMIT)]
    samples = [prefix[i:i + 4] for i in range(0, len(prefix), 4)]
    for i, word in enumerate(samples):
        if word[1] & 0xc0:
            raise ValueError(f"unsupported event or reserved button at sample {i}")
    info.update(movie_sha256=sha, declared=count, trailing_bytes=tail, samples=len(samples),
                prefix_sha256=replay.digest(prefix), vis=int.from_bytes(data[12:16], "little"),
                rate=rate, controllers=controllers, start=start, flags=flags, plugin=plugin.decode(),
                author=text(data[546:768]).decode("utf-8", "replace"),
                title=text(data[196:228]).decode("ascii", "replace"), crc=data[228:232].hex(),
                country=int.from_bytes(data[232:234], "little"))
    return data, samples, info


def game(path, dat, movie):
    survey = runpy.run_path(str(Path(__file__).with_name("survey.py")))
    data, _, sha = survey["cartridge"](path)
    match = survey["catalog_match"](*survey["catalog"](), data, sha,
                                    hashlib.sha1(data, usedforsecurity=False).hexdigest())
    if (not match or match["result"] != "direct" or match["dump_status"] != "verified"
            or match["archive_id"] != dat):
        raise ValueError(f"expected direct verified DAT {dat}")
    # Header agreement can veto a pairing. It cannot identify a revision by itself.
    if (text(movie[196:228]) != text(data[32:52]) or movie[228:232] != data[16:20]
            or movie[232:234] != bytes([data[62], 0])):
        raise ValueError("M64 title, CRC or country disagrees with game")
    return sha


def cleared(samples, field, first, last):
    """One inclusive sample range. Keep the other axis and every unrelated bit."""
    masks = {"A": (0, 0x80), "B": (0, 0x40), "START": (0, 0x10), "R": (1, 0x10),
             "X": (2, 0xff), "Y": (3, 0xff)}
    if field not in masks or not 0 <= first <= last < len(samples):
        raise ValueError("expected A, B, START, R, X or Y and a range within the prefix")
    index, mask = masks[field]
    result = samples.copy()
    for i in range(first, last + 1):
        word = bytearray(samples[i])
        word[index] &= ~mask
        result[i] = bytes(word)
    if result[first] == samples[first]:
        raise ValueError("control must change the first selected sample")
    return result


def probe(args):
    begin = time.monotonic()
    pin, change, expected = args.sha256, None, None
    if args.case:
        pin, dat, save, requests, change, expected = CASES[args.case]
        if args.sha256 and args.sha256 != pin:
            raise ValueError("conflicting case pin")
    if args.trial:
        dat, save, count = args.trial
        requests = int(count)
        if not pin or save not in SAVES or not 1 <= requests <= 8192:
            raise ValueError("trial needs --sha256, a supported save type and 1..8192 requests")
        if args.clear:
            field, first, last = args.clear
            change = field, int(first), int(last)

    movie, samples, info = inspect(args.movie, pin)
    info["result"] = "source_only"
    if args.changes:
        info["changes"] = [[i, f"0x{word[:2].hex()}", *struct.unpack("bb", word[2:])]
                           for i, word in enumerate(samples) if not i or word != samples[i - 1]]
    if args.run:
        sha = game(args.run[1], dat, movie)
        boot = replay.Boot(sha, SAVES[save], args.expansion_pak)
        control = cleared(samples, *change) if change else None
        info.update(requests=requests, preparation_seconds=round(time.monotonic() - begin, 3),
                    result="inspect_scenes_privately" if expected else "exploratory_only")
        info["runs"] = replay.run(args.run, boot, requests, samples, control, baseline=args.baseline,
                                  expected=expected, minimum=change[2] + 1 if change else 1,
                                  repeats=2 if expected else 0)
        if change:
            info["control"] = dict(clear=change[0], first_sample=change[1], last_sample=change[2])
        if expected:
            info["first_changed_scanout"] = expected.scanout
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("movie", type=Path)
    parser.add_argument("--sha256", help="pin the complete M64, including unused bytes")
    parser.add_argument("--changes", action="store_true", help="list prefix changes by sample")
    parser.add_argument("--run", type=Path, nargs=3, metavar=("EXE", "ROM", "NEW_DIR"))
    parser.add_argument("--baseline", type=Path, help="compare with a frozen run directory")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--case", choices=CASES, help="verify a known pin or run both arms twice")
    group.add_argument("--trial", nargs=3, metavar=("DAT", "SAVE", "REQUESTS"),
                       help="exploratory run, save type " + ", ".join(SAVES))
    parser.add_argument("--expansion-pak", action="store_true", help="use 8 MiB for a trial")
    parser.add_argument("--clear", nargs=3, metavar=("A|B|START|R|X|Y", "FIRST", "LAST"),
                        help="add a trial control over one inclusive sample range")
    args = parser.parse_args()
    if (args.baseline or args.trial) and not args.run:
        parser.error("--baseline and --trial require --run")
    if (args.clear or args.expansion_pak) and not args.trial:
        parser.error("--clear and --expansion-pak require --trial")
    if args.run and not (args.case or args.trial):
        parser.error("--run requires --case or --trial")
    try:
        print(json.dumps(probe(args), sort_keys=True))
    except (OSError, ValueError, RecursionError, zipfile.BadZipFile, zlib.error,
            NotImplementedError, struct.error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
