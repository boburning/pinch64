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
llvm-objcopy -O binary "$w/ops.elf" "$w/body.bin"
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
