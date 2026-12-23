#!/bin/sh
# E20 (#4) interpreter opcode tests. Needs the patched upstream trees
# (E20_RUNTIME_DIR, with N64Recomp built in $E20_RUNTIME_DIR/../N64Recomp/build).
# Usage: run.sh WORKDIR
set -e
here=$(cd "$(dirname "$0")" && pwd)
src=$here/../..
rt=${E20_RUNTIME_DIR:-/tmp/ext/N64ModernRuntime}
gen=${E20_RECOMP:-/tmp/ext/N64Recomp/build/N64Recomp}
w=$1
mkdir -p "$w/funcs"
clang --target=mips-linux-gnu -march=mips3 -mabi=32 -fno-pic -mno-abicalls -c "$here/ops.s" -o "$w/ops.o"
ld.lld -m elf32btsmip -Ttext=0x80100000 --section-start=.rodata=0x80108000 -e t_alu "$w/ops.o" -o "$w/ops.elf"
llvm-objcopy -O binary -j .text -j .rodata "$w/ops.elf" "$w/body.bin"
python3 - "$w" <<'PY'
import subprocess, sys
w = sys.argv[1]
body = open(f"{w}/body.bin", "rb").read()
open(f"{w}/image.bin", "wb").write(bytes(0x1000) + body)
syms = []
for line in subprocess.check_output(["llvm-nm", "-S", "--defined-only", f"{w}/ops.elf"], text=True).splitlines():
    f = line.split()
    if len(f) == 4 and f[2] == "T":
        syms.append((int(f[0], 16), int(f[1], 16), f[3]))
syms.sort()
end = max(v + s for v, s, _ in syms)
out = ["[[section]]", 'name = "ops"', "rom = 0x1000", "vram = 0x80100000", f"size = 0x{end - 0x80100000:X}", "functions = ["]
out += [f'    {{ name = "{n}", vram = 0x{v:08X}, size = 0x{s:X} }},' for v, s, n in syms]
out += ["]"]
open(f"{w}/symbols.toml", "w").write("\n".join(out) + "\n")
open(f"{w}/tests.inc", "w").write("static const Test tests[] = {\n" + "".join(
    f'    {{"{n}", 0x{v:08X}u, {n}}},\n' for v, s, n in syms) + "};\n")
open(f"{w}/gen.toml", "w").write(f'[input]\nsymbols_file_path = "{w}/symbols.toml"\nrom_file_path = "{w}/image.bin"\noutput_func_path = "{w}/funcs"\n')
PY
(cd "$w" && E20_LOOKUP_ALL=1 "$gen" gen.toml > gen.log)
inc="-I$rt/N64Recomp/include"
for c in "$w"/funcs/funcs_*.c; do clang -c -O2 -fno-strict-aliasing -w $inc "$c" -o "$c.o"; done
clang++ -std=c++20 -O2 -w $inc -I"$w" "$here/harness.cpp" "$src/cpp/e20_interp.cpp" "$w"/funcs/funcs_*.c.o -o "$w/optest"
cd "$w"
./optest interp image.bin
./optest mixed image.bin
printf '%s test_service\n' "$(llvm-nm ops.elf | awk '$3 == "t_leaf_far" {print $1}')" > bind.txt
E20_BIND=bind.txt ./optest bind image.bin

# Overlay versions through the synthetic image (synthesize.py).
o=$w/ovl
mkdir -p "$o/funcs"
for v in a b c; do
    clang --target=mips-linux-gnu -march=mips3 -mabi=32 -fno-pic -mno-abicalls -c "$here/ovl_$v.s" -o "$o/$v.o"
    ld.lld -m elf32btsmip -Ttext=0x80110000 --section-start=.rodata=0x80110800 -e o_main "$o/$v.o" -o "$o/$v.elf"
    llvm-objcopy -O binary -j .text -j .rodata "$o/$v.elf" "$o/$v.bin"
done
python3 - "$o" <<'PY'
import struct, sys
o = sys.argv[1]
out = []
for plane, v in enumerate("ab"):
    body = open(f"{o}/{v}.bin", "rb").read().ljust(4096, b"\0")
    words = struct.unpack(">1024I", body)
    out += [f"start 80110000 {plane}", f"start 80110044 {plane}"]
    table = words[0x800 // 4 : 0x800 // 4 + 3]
    out += [f"jump 80110018 {t:08X} {plane}" for t in table]
    for kind in ("page", "data"):
        out.append(f"{kind} 80110000 {plane}")
        out += [" ".join(f"{w:08X}" for w in words[i : i + 16]) for i in range(0, 1024, 16)]
open(f"{o}/learn.txt", "w").write("\n".join(out) + "\n")
open(f"{o}/bind.txt", "w").write("")
open(f"{o}/gen.toml", "w").write(f'[input]\nsymbols_file_path = "{o}/symbols.toml"\nrom_file_path = "{o}/image.bin"\noutput_func_path = "{o}/funcs"\n')
PY
python3 "$src/tools/synthesize.py" build "$o/learn.txt" "$o/bind.txt" "$o"
(cd "$o" && E20_LOOKUP_ALL=1 "$gen" gen.toml > gen.log)
python3 "$src/tools/synthesize.py" tables "$o/symbols.toml" "$o/funcs" "$o/tables.txt"
for c in "$o"/funcs/funcs_*.c; do clang -c -O2 -fno-strict-aliasing -w $inc "$c" -o "$c.o"; done
clang++ -std=c++20 -O2 -w $inc -I"$rt/librecomp/include" -I"$o" "$here/overlay.cpp" "$src/cpp/e20_interp.cpp" "$o"/funcs/funcs_*.c.o -o "$o/overlay"
(cd "$o" && E20_SYNTH_IMAGE=image.bin E20_SYNTH_TABLES=tables.txt ./overlay a.bin b.bin c.bin 80110000)
