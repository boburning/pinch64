#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Join a cartridge image and dumps of guest memory into one derived image.

A game may hold its code compressed, or relocate it when it loads it. The
cartridge image then lacks the words that ran, and a code map has no
offsets to give them. Guest memory holds them once the game has loaded
them. `cartridge run --memory PHYSICAL:LENGTH --memory-out FILE` writes a
range of guest memory after the last request of a run.

The derived image is the cartridge image's bytes as given, then each dump
in the order given, with no padding. So the word at physical address P of
dump K is at offset `parts[K].offset + P - (the dump's first address)`.

Print the layout and the SHA-256 of each part and of the whole, as JSON.
A second party who runs the same input on the same build gets the same
dumps, and so the same digests. Nothing here verifies that: the digests
are what such a check compares.

The output names no path. A dump and a derived image of a private game
are private.

Exit status: 0 when the image was written, 2 for usage or an input that
cannot be used.
"""
import hashlib
import json
import os
from pathlib import Path
import runpy
import sys

routes = runpy.run_path(str(Path(__file__).with_name("route_compare.py")))
Refusal = routes["Refusal"]
FORMAT = "pinch64-derived-image"
VERSION = 1
# The first word of a cartridge image in the two orders that are not z64.
SWAPPED = (bytes.fromhex("37804012"), bytes.fromhex("40123780"))


def derive(image, dumps):
    """The derived image of `image` and `dumps`, and its layout."""
    if image[:4] in SWAPPED:
        raise Refusal("the image is not in z64 byte order")
    if not image or len(image) % 4:
        raise Refusal("the image is empty or not whole words")
    if not dumps:
        raise Refusal("no memory dump")
    parts, whole = [], bytearray(image)
    for dump in dumps:
        if not dump or len(dump) % 4:
            raise Refusal("a memory dump is empty or not whole words")
        parts.append({"offset": len(whole), "bytes": len(dump),
                      "sha256": hashlib.sha256(dump).hexdigest()})
        whole += dump
    if len(whole) > routes["LIMIT"]:
        raise Refusal("the derived image is larger than the readers accept")
    return bytes(whole), {
        "format": FORMAT, "version": VERSION,
        "cartridge": {"offset": 0, "bytes": len(image),
                      "sha256": hashlib.sha256(image).hexdigest()},
        "parts": parts,
        "bytes": len(whole), "sha256": hashlib.sha256(whole).hexdigest()}


def write_new(path, data):
    """Create `path` for its owner alone, and leave no part of it behind."""
    try:
        handle = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except OSError:
        raise Refusal("could not create the derived image") from None
    try:
        with open(handle, "wb") as file:
            file.write(data)
    except OSError:
        try:
            os.unlink(path)
        except OSError:
            pass
        raise Refusal("could not write the derived image") from None


def main():
    parser = routes["PrivateParser"](description=__doc__, allow_abbrev=False)
    parser.add_argument("--out", type=Path, required=True, metavar="DERIVED",
                        help="write the derived image to this new file")
    parser.add_argument("image", type=Path, metavar="IMAGE")
    parser.add_argument("dumps", type=Path, nargs="+", metavar="DUMP")
    args = parser.parse_args()
    try:
        loaded = []
        for role, path in (("image", args.image), *(("dump", path) for path in args.dumps)):
            try:
                loaded.append(routes["read_bytes"](path))
            except Refusal as error:
                raise Refusal(f"{role}: {error}") from None
        whole, layout = derive(loaded[0], loaded[1:])
        write_new(args.out, whole)
    except Refusal as error:
        parser.exit(2, f"{error}\n")
    except MemoryError:
        parser.exit(2, "input too large\n")
    print(json.dumps(layout, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
