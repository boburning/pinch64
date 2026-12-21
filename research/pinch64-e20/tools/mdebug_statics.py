"""Emit N64Recomp manual_funcs for IDO static procedures (from .mdebug) missing in the ELF."""
import re, struct, subprocess, sys
elf, mapf, root = sys.argv[1:4]
known = set()
for line in subprocess.run(["nm", elf], capture_output=True, text=True).stdout.splitlines():
    p = line.split()
    if len(p) == 3: known.add(int(p[0], 16))
def sections(path):
    d = open(path, "rb").read()
    shoff, = struct.unpack(">I", d[0x20:0x24]); shentsize, shnum, shstrndx = struct.unpack(">HHH", d[0x2E:0x34])
    hdrs = [struct.unpack(">IIIIIIIIII", d[shoff+i*shentsize:shoff+i*shentsize+40]) for i in range(shnum)]
    strtab = hdrs[shstrndx]
    name = lambda o: d[strtab[4]+o:d.index(b"\0", strtab[4]+o)].decode()
    return d, {name(h[0]): h for h in hdrs}
def procs(path):
    d, secs = sections(path)
    if ".mdebug" not in secs: return [], 0
    text = secs[".text"][5] if ".text" in secs else 0
    h = struct.unpack(">hh" + "i"*23, d[secs[".mdebug"][4]:secs[".mdebug"][4]+0x60])
    isymMax, cbSymOffset = h[9], h[10]; cbSsOffset = h[16]; ifdMax, cbFdOffset = h[19], h[20]
    out = []
    for f in range(ifdMax):
        fd = struct.unpack(">IiiiiiiiiihhiiiiIii", d[cbFdOffset+f*72:cbFdOffset+f*72+72][:72])
        issBase, isymBase, csym = fd[2], fd[4], fd[5]
        for s in range(isymBase, isymBase+csym):
            iss, value, bits = struct.unpack(">iiI", d[cbSymOffset+s*12:cbSymOffset+s*12+12])
            st, sc = bits >> 26, (bits >> 21) & 31
            if st in (6, 14) and sc == 1:  # stProc/stStaticProc in scText
                o = cbSsOffset + issBase + iss
                out.append((value, d[o:d.index(b"\0", o)].decode(), st))
    return out, text
cur = None; place = []
lines = open(mapf).read().splitlines()
for i, line in enumerate(lines):
    m = re.match(r"^(\.\w+)\s+0x", line)
    if m: cur = m.group(1); continue
    m = re.match(r"^ \.text\s+0x([0-9a-f]+)\s+0x([0-9a-f]+)\s+(\S+\.o)", line)
    if m and cur: place.append((cur, int(m.group(1), 16), int(m.group(2), 16), m.group(3)))
funcs = {}
for sec, base, size, obj in place:
    if size == 0: continue
    try: ps, _ = procs(f"{root}/{obj}")
    except FileNotFoundError: continue
    starts = sorted({v for v, _, _ in ps})
    for v, n, st in ps:
        if st != 14: continue
        addr = base + v
        if addr in known or addr in funcs: continue
        nxt = [x for x in starts if x > v]
        end = (nxt[0] if nxt else size)
        funcs[addr] = (f"{n}_{addr:08X}", sec, end - v)
for a, (n, sec, sz) in sorted(funcs.items()):
    print(f'[[input.manual_funcs]]\nname = "{n}"\nsection = "{sec}"\nvram = 0x{a:08X}\nsize = 0x{sz:X}\n')
print(f"# {len(funcs)} static procs", file=sys.stderr)
