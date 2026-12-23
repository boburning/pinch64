#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Make the 7z fixtures in the given directory. See README.md.
set -eu
out=$(cd "$1" && pwd)
source=$(cd "$(dirname "$0")/../../../../pinch64-core/tests/fixtures" && pwd)
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
cd "$work"
python3 - "$source/libdragon-ipl3-compat.z64" <<'PY'
import os, sys
rom = bytearray(open(sys.argv[1], "rb").read())
rom += bytes(range(256)) * 16
os.makedirs("set/empty")
rom[0x3f] = 1
open("set/first.z64", "wb").write(rom)
rom[0x3f] = 2
rom[0::2], rom[1::2] = rom[1::2], rom[0::2]
open("set/二.v64", "wb").write(rom)
open("notes.txt", "w").write("".join(f"line {n}\n" for n in range(900)))
open("empty.txt", "w").close()
open("tool.bin", "wb").write(bytes(range(256)) * 20)
PY
pack() { rm -f "$out/$1"; archive=$out/$1; shift; 7z a -bd -bso0 -mmt=1 "$archive" "$@"; }
pack solid.7z notes.txt empty.txt set
pack separate.7z -m0=lzma -ms=off notes.txt set/first.z64
pack stored.7z -m0=copy -mhc=off notes.txt set/first.z64
pack filtered.7z -m0=bcj -m1=lzma2 tool.bin
7z a -bd -bso0 -mmt=1 -m0=lzma2 "$out/filtered.7z" set/first.z64
pack filtered-game.7z -m0=bcj -m1=lzma2 set/first.z64
pack mixed.7z -m0=bcj2 -m1=lzma -m2=lzma -m3=lzma -mb0s0:1 -mb0s1:2 -mb0s2:3 tool.bin
7z a -bd -bso0 -mmt=1 -m0=lzma "$out/mixed.7z" set/first.z64
7z a -bd -bso0 -mmt=1 -m0=lzma2 "$out/mixed.7z" set/二.v64
pack unreadable-game.7z -m0=ppmd set/二.v64
7z a -bd -bso0 -mmt=1 -m0=lzma2 "$out/unreadable-game.7z" set/first.z64
pack password.7z -psecret -mhe=on set/first.z64
