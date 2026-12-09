# Throughput benchmarks

Reproducible headless measurements of guest execution speed for the
reference session (M3-07, #10). Full speed is about 60 NTSC fields per
second, which is 93.75M retired guest instructions per second.

## Cartridges

`roms.py OUT_DIR` writes three original images. Each is the repository's
libdragon compatibility IPL3 fixture followed by a small guest that first
programs the VI, so `cartridge run --fields` counts fields:

| Image | Guest work | What it measures |
|---|---|---|
| `compute.z64` | Loads, stores, ALU work and a taken branch in cached KSEG0 RAM; no device access | Interpreter fetch, decode, execute and per-tick cost |
| `tone.z64` | Polls AI_STATUS and queues a 1,024-frame square wave whenever the FIFO has room | Uncached register reads and device scheduling |
| `idle.z64` | Enables VI and COP0 timer interrupts and idles in `b .`; the handler counts both kinds at `0x300000` and `0x300004` | Interrupt delivery and idle-loop skipping |

They need no ROM, BIOS or network, so any contributor or CI job can
build them.

## Compare builds

```sh
python3 tools/bench/roms.py /tmp/bench
cargo build --release -p pinch64-headless
cp target/release/pinch64 /tmp/candidate   # and a base build the same way
python3 tools/bench/bench.py --runs 4 /tmp/bench/compute.z64 /tmp/base /tmp/candidate
```

`bench.py` alternates the binaries in each round and reports the best wall
time as fields/s and as guest instructions per second. It exits with
status 1 when any binary's standard output differs from the first
binary's, so a speedup that changes guest behavior fails. Pass more
`cartridge run` options with `--arg`, for example
`--arg=--memory --arg=0x300000:8` on the idle image.

Shared and virtual hosts are noisy. Alternate builds, use the best of
several runs, and treat differences under about 5% as noise. Record the
host, OS, toolchain, both commits and the command with any result.

Retail titles need rendering to get past their first RDP command:
`--features rdp` on the build and `--render` on the run. Keep owned ROMs
and their results local, as [TESTING](../../docs/TESTING.md) requires.

## Profile

On Linux, `perf` works without hardware counters:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release -p pinch64-headless
perf record -g -o compute.data target/release/pinch64 cartridge run --fields 60 /tmp/bench/compute.z64
perf report -i compute.data --no-children --sort symbol
perf report -i compute.data --no-children --sort srcline
```

The reference loop inlines into `Machine::run`, so use `--sort srcline` to
split it. Fat LTO with one codegen unit measured no gain.
