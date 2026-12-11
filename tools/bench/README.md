# Throughput benchmarks

Reproducible headless measurements of guest execution speed for the
reference session ([M3-07 #10](https://github.com/boburning/pinch64/issues/10)).
The guest clock runs at 93.75 MHz. The benchmark cartridges generate about
59.83 NTSC VI fields per guest second (3,094 VI clocks per line and 263 lines
at 48,681,818 Hz). Other VI configurations can produce different rates.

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

`bench.py` rotates build order each round and uses the best wall time for
each build. It counts completed VI fields and compares guest ticks per
wall second to the nominal guest clock. Guest ticks include stalls and
idle advancement. A request that ends without a field counts only
toward the request total. This measures unpaced execution from boot.
Presentation cadence and sustained gameplay need separate measurements.

For unattended comparisons, save the per-round wall times and set a host
timeout for each cartridge invocation.

```sh
python3 -I tools/bench/bench.py --fields 15 --runs 4 --timeout 30 --format json \
  /tmp/bench/compute.z64 /tmp/base /tmp/candidate > /tmp/bench/compute-comparison.json
```

The version 1 `pinch64-throughput-benchmark` result includes the common guest
progress and each build's wall-clock seconds in round order, best time, and
rates from that best time. It is emitted only after every run passes the same
guest-report comparison as the text mode. A timeout, failed invocation, or
different guest report exits nonzero and leaves no summary on stdout. Choose a
timeout for the workload and host. It does not limit guest time.

This command compares builds of the same reference workload. Builds must emit
equivalent version 2 JSON cartridge reports with positive guest-time progress.
For reference/native comparisons, use the
[native CPU diagnostic](../../docs/TESTING.md#opt-in-cranelift-cpu-diagnostic).
Native reports include engine counters and compilation timings, which this
benchmark's equivalence check compares literally. The comparison excludes the executable version and host
OS/architecture fields. The runner reserves `--format` for the report. A
successful `--until-output` run can stop early, including on a request that
found the marker and then halted. The benchmark reports that halt separately.
Pass additional `cartridge run` options in the `--arg=` form, for example
`--arg=--memory --arg=0x300000:8` on the idle image. The idle image finishes
120 fields in well under a second, so give it `--fields 3000` or more.

Shared and virtual hosts are noisy. Run the same executable twice under
different build labels to estimate the spread before interpreting a difference.
Alternate builds and retain the round samples. Record the host, OS, toolchain,
both commits and the command with any result.

Retail titles need rendering to get past their first RDP command:
`--features rdp` on the build and `--render` on the run. Keep private ROMs
and raw retail output out of shared evidence, as the
[decompilation workflow](../../docs/TESTING.md#decompilation-assisted-diagnostics)
and [compatibility evidence](../../docs/TESTING.md#compatibility-evidence-levels)
describe; publish only cleared aggregates such as fields/s.

## Profile

First build a release executable with source line information.

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --locked --release -p pinch64-headless
```

On Linux with access to perf events, sample user-space CPU time with a software
event and read the report in a terminal. The reference loop inlines into
`Machine::run`. Sort by source line to break that total down. Use the profile to
locate the cost and take throughput measurements in a separate unprofiled run.
[perf record](https://man7.org/linux/man-pages/man1/perf-record.1.html)

```sh
perf record -e cpu-clock:u --call-graph dwarf -o /tmp/bench/compute.data -- \
  target/release/pinch64 cartridge run --fields 60 /tmp/bench/compute.z64
perf report --stdio -i /tmp/bench/compute.data --no-children --sort symbol
perf report --stdio -i /tmp/bench/compute.data --no-children --sort srcline
```

If perf events are unavailable, as on some WSL and cloud hosts, GNU binutils
`gprofng` can use clock sampling and print an offline function breakdown.
This covers CPU time. Cache misses, GPU execution, and presentation latency
need separate measurements. [GNU gprofng](https://www.sourceware.org/binutils/docs/gprofng.html)

```sh
gprofng collect app -o /tmp/bench/compute.er \
  target/release/pinch64 cartridge run --fields 60 /tmp/bench/compute.z64
gprofng display text -limit 15 -functions /tmp/bench/compute.er
gprofng display text -source '<pinch64_core::machine::Machine>::run' \
  /tmp/bench/compute.er > /tmp/bench/compute-source.txt
```
