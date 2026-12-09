# Throughput benchmarks

Reproducible headless measurements of guest execution speed for the
reference session ([M3-07 #10](https://github.com/boburning/pinch64/issues/10)).
Full speed is about 59.83 NTSC fields per second: 3,094 VI clocks per line
and 263 lines at 48,681,818 Hz, with about 1,567,040 guest ticks per field
at 93.75 MHz.

## Cartridges

`roms.py OUT_DIR` writes four images. Each is the repository's libdragon
compatibility IPL3 fixture
([Unlicense](../../crates/pinch64-core/tests/fixtures/README.md)) followed
by a small original guest that first programs the VI, so
`cartridge run --fields` counts fields:

| Image | Guest work | What it measures |
|---|---|---|
| `compute.z64` | Loads, stores, ALU work and a taken branch in cached KSEG0 RAM; no device access | Interpreter fetch, decode, execute and per-tick cost |
| `mapped.z64` | The compute loop at KUSEG addresses, for both fetches and data, through one cached TLB entry | TLB translation cost, as in GoldenEye |
| `tone.z64` | Polls AI_STATUS and queues a 1,024-frame square wave whenever the FIFO has room | Uncached register reads and device scheduling |
| `idle.z64` | Enables VI and COP0 timer interrupts and idles in `b .`; the handler counts timer interrupts at `0x300000` and VI interrupts at `0x300004` | Interrupt delivery and idle-loop skipping |

They need no ROM, BIOS or network, so any contributor or CI job can
build them.

## Compare builds

```sh
python3 -I tools/bench/roms.py /tmp/bench
cargo build --locked --release -p pinch64-headless
cp target/release/pinch64 /tmp/candidate   # and a base build the same way
python3 -I tools/bench/bench.py --runs 4 /tmp/bench/compute.z64 /tmp/base /tmp/candidate
```

`bench.py` rotates the build order each round and reports each build's
best wall time as fields/s, as a multiple of full speed and as guest
ticks per second. A tick is one retired instruction, or one tick that
idle-loop skipping passed over, so the idle image's tick rate is not an
instruction rate. It exits with status 1 when any run's standard output
differs from the first build's, so a change meant only for speed fails
if it changes guest behavior. Pass more `cartridge run` options in the
`--arg=` form, for example `--arg=--memory --arg=0x300000:8` on the idle
image. The idle image finishes 120 fields in well under a second, so give
it `--fields 3000` or more.

Shared and virtual hosts are noisy. Alternate builds, use the best of
several runs, and treat differences under about 5% as noise. Record the
host, OS, toolchain, both commits and the command with any result.

Retail titles need rendering to get past their first RDP command:
`--features rdp` on the build and `--render` on the run. Keep private ROMs
and raw retail output out of shared evidence, as the
[decompilation workflow](../../docs/TESTING.md#decompilation-assisted-diagnostics)
and [compatibility evidence](../../docs/TESTING.md#compatibility-evidence-levels)
describe; publish only cleared aggregates such as fields/s.

## Profile

On Linux, `perf` works without hardware counters:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --locked --release -p pinch64-headless
perf record -g -o compute.data target/release/pinch64 cartridge run --fields 60 /tmp/bench/compute.z64
perf report -i compute.data --no-children --sort symbol
perf report -i compute.data --no-children --sort srcline
```

The reference loop inlines into `Machine::run`, so use `--sort srcline` to
split it.
