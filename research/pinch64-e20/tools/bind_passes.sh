#!/bin/sh
# E20 (#4) service binding for a game whose SDK code is inflated at run time.
# Frozen procedure: pass 0 matches the ROM after the header; each later pass
# runs the zero-code learning run with the bindings so far, and matches the
# RAM dump written when the interpreter stops (or when the run ends). Stops
# when a run ends normally or a pass finds no new binding; at most 3 passes.
# A run that still stops is a recognizer gap (G4 Fail), reported, not fixed
# by hand.
# Usage: bind_passes.sh HOST ROM POLL STOP_READ SIGNATURES CALLS OUTDIR
set -u
host=$1 rom=$2 poll=$3 stop=$4 sigs=$5 calls=$6 out=$7
tools=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
# IPL3 loads ROM 0x1000 at the header entry, 1 MiB lower for the 6103 family
# (post-freeze change 3: the frozen script used the header entry).
entry=$(python3 -c "import struct,sys;print(hex(struct.unpack_from('>I',open(sys.argv[1],'rb').read(),8)[0] - int(sys.argv[2])))" "$rom" "${E20_ENTRY_ADJUST:-0}")
python3 "$tools/recognize.py" match --signatures "$sigs" --calls "$calls" --image "$rom" \
    --offset 0x1000 --vram "$entry" > "$out/bind0.txt" 2> "$out/match0.log"
cp "$out/bind0.txt" "$out/bind.txt"
for pass in 1 2 3; do
    E20_ZERO_CODE=1 E20_BIND="$out/bind.txt" E20_LEARN="$out/learn$pass.txt" E20_RAM_DUMP="$out/ram$pass.bin" \
        E20_STOP_AT_READ="$stop" "$host" "$rom" "$poll" 100000 > "$out/run$pass.log" 2>&1
    rc=$?
    echo "pass $pass: run rc=$rc, $(wc -l < "$out/bind.txt") bound"
    [ $rc -eq 0 ] && break
    python3 "$tools/recognize.py" match --signatures "$sigs" --calls "$calls" --image "$out/ram$pass.bin" \
        --vram 0x80000000 > "$out/bindram$pass.txt" 2> "$out/match$pass.log"
    sort -u "$out/bind.txt" "$out/bindram$pass.txt" > "$out/bind.new"
    if cmp -s "$out/bind.new" "$out/bind.txt"; then
        echo "pass $pass: no new binding; recognizer gap"
        exit 1
    fi
    mv "$out/bind.new" "$out/bind.txt"
done
