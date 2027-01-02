# Throughput benchmarks

Reproducible headless measurements of guest execution speed ([M3-07 #10](https://github.com/boburning/pinch64/issues/10)).
The guest clock runs at 93.75 MHz. The benchmark cartridges generate about
59.83 NTSC VI fields per guest second (3,094 VI clocks per line and 263 lines
at 48,681,818 Hz). Other VI configurations can produce different rates.

## Cartridges

`cargo xtask roms OUT_DIR` writes the images below. Each is the repository's libdragon
compatibility IPL3 fixture
([Unlicense](../../crates/pinch64-core/tests/fixtures/README.md)) followed
by a small original guest that programs the VI before its main loop, so
`cartridge run --fields` counts fields:

| Image | Guest work | What it measures |
|---|---|---|
| `calls.z64` | Calls a leaf 1,048,576 times and copies the link in the slot | Calls, returns and link values |
| `two-calls.z64` | Calls an earlier leaf twice per iteration with different arguments | Short callers sharing a callee |
| `likely.z64` | Counts every other delay slot of a BEQL | Annulled slot and discarded clock |
| `leaves.z64` | Adds four dependent operations before each return in `calls` | Register work inside a call loop |
| `compute.z64` | Loads, stores, ALU work and a taken branch in cached KSEG0 RAM; no device access | CPU execution and per-tick cost |
| `product.z64` | Mixes both halves of a MULTU product into a cached word in the branch slot | HI/LO updates, multiply timing and dependent loads across iterations |
| `weighted.z64` | Multiplies packed node values by 16 to recover the next address and weight | MULTU, dependent MFLO and MFHI, both sums, cached pointer chasing |
| `palette.z64` | Expands 1,024 indices through a four-word palette | Resident byte and word lookups, uncached halfword output in a branch slot |
| `posted.z64` | Writes 8,192 seven-word records to uncached RAM | Consecutive SW and store-buffer admission |
| `dma-rows.z64` | Queues an SP DMA read and write across the end of DMEM | CPU stalls during SP DMA and a running RSP |
| `dma-idle.z64` | The same transfers during a cached CPU wait for an SP interrupt | DMA, flag loads and interrupt entry |
| `clock.z64` | Subtracts consecutive Count samples and masks Status | Live COP0 reads, immediate ALU interlocks and repeated passes |
| `enable.z64` | Counts enabled iterations before and after toggling Status.IE | COP0 writes, dependent reads and waits across repeated passes |
| `deadline.z64` | Polls idle SP registers and memory until a Count deadline | Whole iterations, interlocks and a changing cached timestamp |
| `filter.z64` | Counts and sums the interior values in 1,024 rows of sixteen consecutive integers | Two forward branches, their slots and the loop backedge |
| `checked.z64` | Accumulates a running sum of signed bytes into a 64-bit total | LB to ADDI interlock, signed ADD and DADD, DADDI in a loop slot |
| `odds.z64`, `odds-sparse.z64` | Sum odd numbers while keeping fifteen of sixteen inputs or the complementary one | Identical prefix length, opposite branch frequencies and a shared backedge |
| `shared-tail.z64`, `shared-tail-sparse.z64` | Count complementary subsets of a countdown, then sum all terms | Two loops enter the same three-word tail with different branch outcomes |
| `compare.z64` | Count 8,192 comparisons against 4,096 | Read the condition bit after a dependent single-precision comparison |
| `bc1.z64` | Count the same true conditions in the slot of BC1TL | Branch decisions after a live FCSR change and slot annulment |
| `dot.z64` | Accumulates alternating single-precision products through a cached word | COP1 transfers, adjacent results and operand-dependent latency |
| `ties.z64`, `ties-zero.z64` | Sum the excess of a halfway product over 1.5 | Nearest-even and toward-zero rounding, CFC1, exact subtraction and addition |
| `scale.z64` | Sums integers after scaling by 1.5 and truncating | GPR and COP1 moves, conversions, dependent arithmetic |
| `folded.z64` | Sums successive integers and commits each one in a BEQ slot | Constant predicate, load interlock, cached slot store |
| `replacement.z64`, `replacement-alias.z64` | Alternate two instructions at a hot PC, then run a stable loop | I-cache visibility and index collisions |
| `overlay.z64`, `overlay-same.z64` | Replace a branch slot by PI DMA, run once before invalidation and then restore the first image | Distinguish RAM contents from the visible instruction on the next page |
| `indirect.z64`, `indirect-same.z64` | Make four calls from one JALR through a table | Withhold two destinations while keeping a one-target control |
| `phases.z64` | Changes from many short-lived counting loops to a single repeated sum | A changing working set of code |
| `lanes.z64` | Weigh bits at 768 forward branches per row | Block lookups after taken and untaken slots |
| `mixchain.z64` | Chain 640 products per row through LO | Block lookups after multiply waits |
| `masked-dot.z64` | Load 320 odd weights per row and select products by row bits | Mixed waits and forward slots with live data |
| `ring.z64` | Follows 64 cached node offsets, increments each visited count and reloads it into a running sum | Transfers with load-dependent addresses, store visibility and interlocks |
| `ring-unrolled.z64` | Visit four successive nodes in a 31-word loop | Dependent visits under one branch |
| `streams.z64` | Fills 256 cached bytes in descending order, flips the low 16 bits of each word and copies the result back one byte at a time | Cursor increments and interlocks across live cache lines |
| `ring-next.z64` | Load the next node offset in the branch slot | Carry a load-use wait into the next pass |
| `ring8.z64`, `ring16.z64` | Follow halfword offsets and update byte or halfword counts | Cached narrow accesses, byte wrap and zero extension |
| `ring64.z64` | Follow word offsets and update doubleword counts | Cached LD and SD, including reloading a dirty doubleword |
| `ring-cop1.z64` | Visit the same nodes through paired floating-point registers | Cached LDC1 and SDC1, DMFC1 and DMTC1, and an immediate reload |
| `mapped.z64` | The compute loop at KUSEG addresses, for both fetches and data, through one cached TLB entry | TLB translation cost, as in GoldenEye |
| `tone.z64` | Polls AI_STATUS and queues a 1,024-frame square wave whenever the FIFO has room | Uncached register reads and device scheduling |
| `idle.z64` | Enables VI and COP0 timer interrupts and idles in `b .`; the handler counts timer interrupts at `0x300000` and VI interrupts at `0x300004` | Interrupt delivery and idle-loop skipping |
| `rsp.z64` | The tone guest while the RSP runs an endless loop of scalar, DMEM and vector instructions | An RSP that stays local through CPU memory stalls, the best case for clocking it in bulk |
| `rsp-compute.z64` | The same RSP loop alongside the cached CPU compute loop | CPU execution while the RSP runs local instructions |
| `rsp-products.z64` | Four 16.16 products per lane and a counted restart | Generated integer vector work and accumulator writeback |
| `rsp-vector-entry.z64` | Same products with the loop decrement after the vector work | Repeated branches to vector code in local RSP windows |
| `rsp-sums.z64` | VADD and VSUB with mixed carry and borrow | Signed saturation, raw accumulator results and cleared flags |
| `rsp-select.z64` | All four comparisons, a dependent merge and a counted CPU loop | Equal-lane rules, signed extremes, flag publication and branch-slot results |
| `rsp-clip.z64` | Three clipping operations with flag reads between them | Extended equality, signed readback and a one's-complement limit in the branch slot |
| `rsp-logic.z64` | Six bitwise operations, accumulator reads and a lane move | Routed operands, all three slices, partial writes and a branch-slot read |
| `rsp-fractional.z64` | VMULF and VMACF with a counted restart | Signed rounding, saturation and all three accumulator slices |
| `rsp-transfers.z64` | Copy a changing count across the DMEM boundary while the CPU sums a series | Generated vector loads and stores, clipping, wrap and a branch slot |
| `rsp-quad.z64` | Load from every DMEM alignment and store two rows while the CPU sums a series | LQV and SQV row limits, partial vector updates and a branch slot |
| `rsp-bytes.z64` | Read the tail of a partially loaded vector and pass it through scalar registers | LRV, odd elements, sign extension, end-byte wrap and truncation |
| `rsp-packed.z64` | Read four packed vectors on each trip around DMEM and combine two of them | LPV and LUV window wrap, lane shifts and a branch slot |
| `rsp-status.z64` | Polls SP_STATUS until BREAK, reads the DMEM count and restarts the RSP | CPU status polls while the RSP runs a local task |
| `rsp-signal.z64` | The RSP polls SP_STATUS while the CPU sums a series and changes signals | A status read in a branch slot and a CPU write between local windows |
| `rsp-call.z64`, `rsp-call-live.z64` | Call a helper to read SP_STATUS, then test HALT in the caller | Status waits through calls and a control with work in the branch slot |
| `rsp-flag.z64` | The same RSP loop while the CPU waits on a cached flag set by the VI handler | Branch, delay-slot load and interlock timing across interrupts |

They need no ROM, BIOS or network, so any contributor or CI job can
build them.

## Compare builds

Create a fresh directory for the fixture, binaries and results. Set
`comparison` to its absolute path and keep it for both builds.

```sh
comparison=$(mktemp -d)
cargo xtask roms "$comparison"
```

Run this block from the root of each clean checkout. Set `label=base`
in the base checkout and `label=candidate` in the candidate checkout.
Explicitly select the native Rust target and anchor both Cargo output
directories to the checkout. Keep each checkout and its build directories
idle until its copy finishes.

```sh
label=base
(
  set -eu
  output="$comparison/$label"
  mkdir "$output"
  build_dir="$PWD/target/bench"
  host=$(rustc --print host-tuple)
  CARGO_BUILD_BUILD_DIR="$build_dir" cargo build --locked --release \
    --target "$host" --target-dir "$build_dir" -p pinch64-headless --bin pinch64
  cp "$build_dir/$host/release/pinch64" "$output/pinch64"
  git rev-parse HEAD > "$output/commit"
  (cd "$output" && sha256sum pinch64 > SHA256SUMS)
)
```

The copy and its recorded checksum follow a successful build. After a
failure or interruption, retry in a fresh comparison directory if the
artifact directory already exists. Check both copies against the recorded
checksums before comparing them.

```sh
(cd "$comparison/base" && sha256sum -c SHA256SUMS) &&
(cd "$comparison/candidate" && sha256sum -c SHA256SUMS) &&
cargo xtask bench run --runs 4 --baseline 1 "$comparison/compute.z64" \
  "$comparison/base/pinch64" "$comparison/candidate/pinch64"
```

Keep both build directories until the copies, checksum checks and comparisons
finish. Preserve the comparison directory and results before following
[build output cleanup](../../docs/DEVELOPMENT.md#build-output-cleanup) in each checkout.

`cargo xtask bench run` rotates build order each round and uses the best wall time for
each build. Treat that rate as a ceiling. For a performance decision,
use `--baseline` to report paired median changes and the observed range
alongside unchanged repeats. It counts completed VI fields and
compares guest ticks per wall second to the nominal guest clock.
Guest ticks include stalls and idle advancement.
Each process sample runs from launch through exit on a monotonic clock.
The child writes its report and diagnostics to separate temporary files.
The runner hashes the builds and reads those files outside the timed interval.
A request that ends without a field counts only
toward the request total. This measures unpaced execution from boot.
Presentation cadence and sustained gameplay need separate measurements.
For real-time claims measured under WSL, keep [clock agreement evidence](#check-wsl-clock-evidence)
for the same timed interval; a guest clock reading alone is not wall time.

For unattended comparisons, save the per-round wall times and set a host
timeout for each cartridge invocation.

```sh
cargo xtask bench run --fields 15 --runs 4 --timeout 30 --format json --baseline 1 \
  "$comparison/compute.z64" "$comparison/base/pinch64" \
  "$comparison/candidate/pinch64" > "$comparison/compute-comparison.json"
```

The version 2 `pinch64-throughput-benchmark` result includes the common guest
progress and each build's executable SHA-256, wall-clock seconds in round
order, best time, and rates from that best time. `execution_samples` holds the
[RSP issue measurements](#compare-rsp-execution) in the same round order as
`wall_seconds`. Missing measurements remain `null`.

`--baseline N` selects a **1-based BUILD argument position** for elapsed
comparisons: `1` is the first executable argument, `2` is the second, and
so on. It requires at least two BUILD arguments. Each other position is
compared with that baseline, even when positions use the same path or
executable hash with different RSP modes. It selects the
timing baseline; all runs still have to match the first guest report under
the existing observation checks. Without this option, valid runs keep the
existing text output and JSON fields.

Each comparison pairs the samples from the **same round**. The absolute
change is `candidate_seconds - baseline_seconds`; the relative change is
that difference divided by the baseline seconds **in that round**. Negative
means less elapsed time, positive means more. A relative change of `-0.1`
is a 10% reduction in elapsed time. The median is calculated separately over
the absolute changes and the per-round relative changes. The spread is the
observed minimum and maximum, not a confidence interval.

For example, baseline times `[10, 10, 10]` and candidate times `[5, 11, 12]`
give changes `[-5, +1, +2]` seconds. The candidate's best time is lower,
while the paired median change is **+1 second (+10%)**. The observed ranges
are **-5 to +2 seconds** and **-50% to +20%**. Best rates and paired changes
describe different parts of the same retained samples.

With `--baseline`, JSON adds an optional `paired_comparisons` array in
candidate BUILD order, excluding the baseline itself:

| Field in each comparison | Meaning |
| --- | --- |
| `baseline_build_index`, `build_index` | 1-based positions in the top-level `builds` array; identify the comparison arms even when paths repeat |
| `sample_count` | Number of matching round pairs |
| `descriptive_only` | Always `true`; these summaries do not establish significance or a performance acceptance gate |
| `process_wall.change_seconds` | Absolute changes in full-process wall time |
| `process_wall.relative_change` | Relative elapsed changes, as fractions rather than percentages |

Every `change_seconds` and `relative_change` object contains `samples` in
round order, `median`, `min` and `max`. Text prints the medians and ranges,
with relative changes formatted as percentages. A single pair is explicitly
labeled descriptive in text; its count is `1` and its median, minimum and
maximum are the same observed value. The summaries use the rounds already
collected by this invocation, with no additional runs or saved-report import.
For an even sample count each median averages the two middle values.

Timing samples used for paired summaries must be positive and finite;
overflowed changes fail without a summary.

Both modes interpret build
arguments as file paths, including bare filenames in the current directory.
They hash the executable files outside the measured interval and require the
same hashes after the last sample. Use the staged copies for the entire run
and match the reported hashes to the recorded build hashes. A changed
executable, timeout, failed invocation, or different guest report exits nonzero
and leaves no summary on stdout. Choose a host timeout for the workload.
Forced termination has a separate five-second grace period. An unconfirmed
worker exit stops subsequent launches, including survey retries and sweeps.

A differing common report includes one JSON Pointer and bounded, escaped
baseline/current values on stderr, for example `/fields/1/audio/sha256`.
Object keys are checked in sorted order and arrays in index order; missing
values remain distinct from `null`. This locates an observation already in the
reports, not the first incorrect guest instruction or earliest guest-time
difference. Truncated values and paths are marked explicitly.

Builds must emit equivalent version 2 JSON cartridge reports with positive
guest-time progress. The comparison excludes executable version, host
OS/architecture and validated RSP block measurements, which remain available
separately in every JSON execution sample.

Unknown or incomplete execution schemas fail. All other guest fields
remain in the exact comparison, including unfamiliar fields.
Older version 2 builds can omit `save.busy` or `eeprom_activity`. The
benchmark warns on mixed availability, requires consistent presence for
each build and compares each observation across all builds that supply it.
An explicit `null` EEPROM observation means no EEPROM and counts as present.
The rest of the save report and state digest still have to match.
The runner reserves `--format` for the report. A
successful `--until-output` run can stop early, including on a request that
found the marker and then halted. The benchmark reports that halt separately.
Pass additional `cartridge run` options in the `--arg=` form, for example
`--arg=--memory --arg=0x300000:8` on the idle image. The idle image finishes
120 fields in well under a second, so give it `--fields 3000` or more.

For `calls` and `leaves`, check the iteration count and the low word of the link
at the uncached result marker. The call at 0x800004b4 returns to
0x800004bc. Use 24 fields without the marker stop for timing. The empty
leaf in `calls` exercises just the return and its slot.
`leaves` adds dependent register work before that pair.

```sh
for rom in calls leaves; do
  pinch64 cartridge run --fields 24 --format json \
    --until-memory 0x300000:00100000800004bc "$rom.z64"
done
```

In `two-calls`, iteration `i` passes `i` and `i − 1` to the same leaf.
The arguments sum to the first `n` odd numbers, or `n²`, for
`n = 1,048,583`. Each trip also adds the links 0x800004d8 and 0x800004e4.
Check the low words of the trip count, visit count, argument sum, link
sum and final link. For timing use 24 fields without the stop.

```sh
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:001000070020000e00e000319bc04424800004e4 two-calls.z64
```

For `likely`, both successors are PC+8. Of 1,048,576 decisions, the
524,288 even countdown values execute the increment in the slot. Check
`--until-memory 0x300000:0010000000080000`. Use 16 fields
without the marker stop for timing.

For `streams`, the first and last words start as `ff fe fd fc` and
`03 02 01 00`. XOR with `0000ffff` gives the two big-endian results
published at physical 0x300000. Check for a completed pass, then
compare longer runs without the early stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:fffe02030302feff streams.z64
```

For `palette`, the repeating indices 3, 1, 0, 2 select the low halfwords
D44D, B22B, A11A, C33C. The final group starts at byte offset 2,040 in
the output. Check it, including the untaken branch's slot. For timing, omit the stop and compare 60 requests.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x3007f8:d44db22ba11ac33c palette.z64
```

For `posted`, each record at 0x200000 + 28 × index ends with the
running XOR and sum. XOR of 1 through 8,192 is 0x2000. Applied to
0x02030405 this gives 0x02032405. Their sum is 8,192 × 8,193 / 2,
or 0x02001000. Check the final eight bytes of the last record. For
timing, omit the stop and compare 24 requests.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x237ff8:0203240502001000 posted.z64
```

### SP DMA fixtures

Generate the images with [`cargo xtask roms OUT_DIR`](#cartridges).
These compare transfers across builds. Use the [model and console observations](../../docs/ARCHITECTURE.md#sp-dma-timing)
for hardware timing and the [focused tests](../../docs/TESTING.md#sp-dma-timing)
for individual boundaries.

For `dma-rows`, the CPU alternates cached loads 8 KiB apart while the
SP reads 16 rows into DMEM from offset 0xF80 and writes them back from
the same offset. Each row holds eight big-endian words. Row `r` starts at
source word `12*r` and destination word `16*r`. For `r` and `j` from 0 to 15,
expect word `16*r+j` at 0x300000 to be `0x12340000 + 12*r + j` if `j < 8`,
and `0x76543210` otherwise. The 1,024 bytes have SHA-256
`382f46348b66ca6ae7a243f9d7804807cca6e60d3d8e72225ebf4b568fc45f44`.
The RSP writes 64 × 65 / 2 at DMEM 0x800, outside the wrapped transfer.
The CPU publishes this sum after both DMA and the RSP stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --memory 0x300000:1024 --until-memory 0x300400:00000820 dma-rows.z64
```

Check both the stop and the array. Then omit the stop, add
`--memory 0x300400:4 --replay-trace --rsp-block-stats` and compare three
requests with and without `--roundtrip-after 1`. Check equal guest ticks,
state, memory, field traces and total RSP issues. Repeat with
`PINCH64_NATIVE_RSP=0` and `1` on a build with `native-rsp`.

For `dma-idle`, require the same 1,024 bytes and sum. The CPU waits in
a self-branch with a cached load in its delay slot. The SP interrupt
handler writes the low seven bits of SP_STATUS to that flag, then
acknowledges the interrupt. Expect the CPU to publish `0x43` (HALT, BROKE
and interrupt on BREAK, with DMA busy and full clear) beside the sum.
Clearing the interrupt-on-BREAK command in the generator
should leave both result words zero and exhaust the request budget.

```sh
pinch64 cartridge run --fields 4 --format json --memory 0x300000:1024 \
  --until-memory 0x300400:0000082000000043 dma-idle.z64
```

Repeat the sustained and restore checks above with
`--memory 0x300400:8`. Keep `dma-rows` as the stalled CPU control.
For timing, run the same image for 24 requests without tracing,
round trips or counters on each build.

### Clock and instruction timing fixtures

For `clock`, eight instructions including the branch slot and two
interlocks take ten clocks. Count advances once per two clocks, so the
last two samples differ by five even across wrap. Status has IM0 set
with interrupts disabled. Check both words, then omit the stop for timing.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000000500000100 clock.z64
```

For `enable`, begin with Status clear, including every interrupt mask.
Each pass reads the current Status, toggles IE, then reads it again.
Of 16,383 passes, 8,191 start enabled and 8,192 finish enabled. Check
the two sums in that order. For timing, omit the memory stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:00001fff00002000 enable.z64
```

For `deadline`, start a warm lap at the ADDIU. SP_STATUS issues at +1.
Let `e` be 1 if the lap starts at tick residue 0 modulo 3 and 0 otherwise.
The register waits are 21 + `e` for SP_STATUS and 38 for SP_PC. DMEM
and IMEM issue at +64 + `e` and +94 + `e`, both short (27). There are
six interlocks from SP_STATUS, both local loads, the Count read before
SUBU, a cached store and a cached load. With 27 issues the lap takes
146 + `e` clocks. Within two laps the start reaches residue 0 and stays
there.

From the timestamp MFC0 to the expiry MFC0 count seven issues in the
helper, two on return and twelve in the next lap. All six interlocks
and all four waits fall in this interval. The age is
`21 + 6 + 22 + 38 + 27 + 27 = 141` clocks. Depending on the opening
half, this gives 70 or 71 Count increments. The adjacent result is
`((3 + HALT) ^ PC ^ DMEM ^ IMEM) << 2`,
with inputs 1, 4, 0x56 and 0x4b. Check both ages in
separate runs. The stops sample memory at request boundaries. Omit
them for timing.

```sh
for age in 00000046 00000047; do
  pinch64 cartridge run --fields 4 --format json \
    --until-memory "0x300000:${age}00000074" deadline.z64 || exit 1
done
```

### CPU throughput fixtures

For `weighted`, a stride of 23 visits all 64 nodes in a circuit.
Multiplying the packed value by 16 puts the weight in HI and the next
address in LO. Each weight from 0 to 15 occurs 1,024 times across the
16,384 visits, giving 122,880. In the low word of the address sum the
base contribution wraps to zero. The offsets sum to
`256 × 16 × (0 + … + 63) = 8,257,536`. Check both words before
timing without the stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0001e000007e0000 weighted.z64
```

For `folded`, each pass loads the previous term, increments it and adds
it to the sum. BEQ compares zero with itself. Its slot stores the new
term for the next pass, and the branch skips a write of −1 to the sum.
After 8,192 passes the two words are 8,192 and
`8192 × 8193 / 2 = 33,558,528`. Check the two results
before timing without the stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000200002001000 folded.z64
```

For `replacement`, each phase adds one or two in a branch slot on 8,192
visits. An uncached store switches the instruction in RAM. One more
visit must still see the old slot before a hit invalidate. That increment
plus the new immediate must equal three. A final visit after the last
invalidation adds one. The first four words record the sum
(`phases / 2 × 3 × 8193 + 1`), accumulated error bits, phase count and
last instruction in RAM. The two cases run 258 and 256 phases.

```sh
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:00306184000000000000010226b50001 replacement.z64
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:00300181000000000000010026b50001 replacement-alias.z64
```

For `overlay`, a loop ends in a BNE at physical `0x1ffc`. Its slot
adds one to the total. After `n = 0x60123` visits, PI DMA copies eight
bytes from cartridge offset `0x1400` to `0x2000`, replacing the slot
with an add of two and preserving the following return. After PI
completion the guest reads the word uncached and calls the loop once,
then invalidates the I-cache line and calls it for another `n` visits.
It repeats the sequence from cartridge offset `0x2c00` to restore the
first slot. The seven output words are the first total, then for each
transfer the word in RAM, the total after one visit with the old slot
and the total after `n` visits with the new slot. The final total is
`4n + 3`. The same transfers in `overlay-same` always copy the add of
one and give `3n + 2`.

For `indirect`, a single JALR visits A, B, A and C. The functions start
at physical `0x1fd0`, `0x2fd0` and `0x3fd0`. Each has a loop branch
and slot on opposite sides of a 4 KiB boundary. The four calls run
`2^20`, `2^19`, `2^18` and `2^18` iterations. Each iteration adds
the function's weight (5, 9 or −13) to a running total and to one
of four bins. The result records each successive total, the sum of
one-based call numbers over all loop slots, the call count and the sum
of the call numbers on return. Bits 2 and 3 of the descending count
select the bin, so the last four words each equal a quarter of the
final total. In `indirect-same` all four pointers select A.

```sh
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:0006012326b50002000601240012036a26b500010012036c0018048f overlay.z64
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:0006012326b5000100060124000c024726b50001000c02480012036b overlay-same.z64
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:005000000098000000ac000000780000003c0000000000040000000a001e0000001e0000001e0000001e0000 indirect.z64
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:0050000000780000008c000000a00000003c0000000000040000000a00280000002800000028000000280000 indirect-same.z64
```

For `phases`, 264 distinct loops each visit four bins 2,048 times
apiece. They publish the total number of visits, 2,162,688. Each bin
holds `2,048 × (1 + … + 264) = 71,639,040`. A different loop then
sums 262,143 entries from those bins. The low word of the result is
`0x7bbae000`.

```sh
pinch64 cartridge run --fields 24 --format json \
  --until-memory 0x300000:002100007bbae000 phases.z64
```

For throughput, compare fresh invocations at 24 and 72 fields with
`--memory 0x300000:8` and no early stop. Check guest reports first.
The difference isolates work in the repeated sum.

For the cost of forward branches and multiply waits use three
unrolled loops with row numbers 8,191 down to zero. They publish a count
and a low word, then spin.

* `lanes` counts 768 slots per row. Each of the weights 1 through 768
  contributes on 4,096 rows, for a sum of `4096 × 768 × 769 / 2`.
* `mixchain` starts at 3. Each row maps `x` to `a × x + b` modulo 2³²,
  with `a = 257^640` and `b = sum(i × 257^(640 − i), i = 1…640)`.
  Replace `(a, b)` by `(a², (a + 1) × b)` thirteen times to get the
  transform for all rows. Expect 8,192 × 640 products.
* `masked-dot` counts all 320 products per row. For column `i` from 0
  through 319, set `m = 1 << (i mod 13)`. The rows with that bit set
  form 2,048 pairs summing to `8191 + m` each. Multiply that total by
  the column weight `2 × i + 1` and sum across columns.

```sh
pinch64 cartridge run --fields 40 --format json \
  --until-memory 0x300000:0060000048180000 lanes.z64
pinch64 cartridge run --fields 40 --format json \
  --until-memory 0x300000:005000009c280003 mixchain.z64
pinch64 cartridge run --fields 40 --format json \
  --until-memory 0x300000:0028000036769800 masked-dot.z64
```

Flip one low bit of each objective and require a failure. Compare fixed
4- and 24-field runs without an objective. Check the entire guest
report. Some guests reach the final spin
before field 24, so keep the same endpoint on both sides.

For `filter`, exclude the first and last value of each row from the
integers 1 through 16,384. The remaining values form 7,168 pairs that
each sum to 16,385. Expect 14,336 values totaling 117,447,680. Check
both words before timing without the early stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000380007001c00 filter.z64
```

For `checked`, adding 129 to the signed bytes −128, 1, 127 and −1 gives
1, 130, 256 and 128. The first four partial sums are 1, 131, 387 and
515. After subtracting one per sample they contribute 1,030. Each group
adds 515 to the starting sum of the next, increasing its contribution
by 2,060. The first 4,096 groups therefore total `1030 × 4096²`.
Check all eight bytes before timing. The running word sum fits in 32
bits, but the final total needs a doubleword.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000000406000000 checked.z64
```

For both `odds` guests the branch slot counts 16,384 inputs. The sparse
case keeps 1,024 values of the form `32k + 1` for `k` from 0 through 1,023.
Their sum is 16,761,856. The first 16,384 odd numbers sum to 16,384²,
so the remaining 15,360 values sum to 251,673,600. Check the total count,
kept count and sum, then time each workload without the early stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000400000003c000f003c00 odds.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:000040000000040000ffc400 odds-sparse.z64
```

Both `shared-tail` guests first visit the tail 8,192 times with a zero
input. The second loop counts down from 65,536. The sparse variant counts
the 4,096 multiples of 16 and the other counts the remaining 61,440 inputs.
After decrementing in the slot, both sum all values from 65,535 through
zero, giving `65,535 × 32,768 = 2,147,450,880`. The final slot counts all
65,536 terms. Check the three words, then time both branch
frequencies without the early stop.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0000f0007fff800000010000 shared-tail.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:000010007fff800000010000 shared-tail-sparse.z64
```

For `dot`, each pair contributes `1.5 × 2.5 + 2 × 2.5 = 8.75`. The
8,192 pairs give exactly 71,680, with 5 as the last product. All partial
sums are multiples of a quarter within binary32 precision. Verify both
words, then omit the early stop for timing.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:478c000040a00000 dot.z64
```

For `ties`, one unit in the last place at 1.5 is 2⁻²³. The exact
product `(1 + 2⁻²³) × 1.5` is 1½ units above 1.5. Nearest-even
rounds that excess to two units. Toward zero rounds it to one in
`ties-zero`. Subtracting 1.5 and summing 16,384 times gives 2⁻⁸ and
2⁻⁹ respectively. Check the sum, last product and FCSR sampled just
after multiplication. Both set the Inexact cause and flag. The low
bit identifies the toward-zero control.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:3b8000003fc0000200001004 ties.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:3b0000003fc0000100001005 ties-zero.z64
```

For `compare` and `bc1`, the integers from 8,192 down to 1 convert exactly to single
precision. The last 4,096 satisfy the inclusive comparison, including the
final input. The first reads the condition through CFC1 each time.
The second adds one only in a live slot and reads the final condition
after the loop. Check `--until-memory 0x300000:0000100000000001`. Omit the stop for timing over 24 fields.

For `scale`, each pair of positive inputs `2k − 1` and `2k` produces
`3k − 2` and `3k` after multiplying by 1.5 and truncating. All products
are exact in binary32. Summing `6k − 2` for `k = 1..4096` gives 50,335,744.
The last integer is 12,288.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0300100000003000 scale.z64
```

For `ring`, node `i` points to `17(i+1) mod 64`. Each step advances by
one modulo 4. Every fourth visit advances by 36 modulo 64, cycling
through all 16 nodes of one residue class because 9 and 16 are coprime.
The four classes cover all 64 nodes. Each receives 256 visits in 16,384
steps, so the reloaded counts sum to
`64 × 256 × 257 / 2 = 0x00202000`. The last value is `0x00000100`.
In `ring-unrolled`, four dependent visits share a single branch. The
4,096 passes must give the same two words. Unrolling
changes the number of guest instructions between visits.
In `ring-next`, the branch slot loads the offset for the next pass.
The first ADDU consumes it immediately. Check the same sum and final
value. The same values hold for `ring16`, `ring64` and `ring-cop1`. The latter
moves each count through odd-numbered floating-point registers with FR
clear. In `ring8` each count wraps to zero on
the last visit, so the sum is `64 × 255 × 256 / 2 = 0x001fe000`.
Check both words, then omit the early stop for a paired timing run.

```sh
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring-unrolled.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring-next.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring16.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring64.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:0020200000000100 ring-cop1.z64
pinch64 cartridge run --fields 4 --format json \
  --until-memory 0x300000:001fe00000000000 ring8.z64
```

### RSP synchronization fixtures

For `rsp-status`, the RSP increments the DMEM count once for each of
1,024 iterations before BREAK sets HALT and BROKE. The CPU copies the
count and the status word that ended the wait to RDRAM before restarting
the task. Check both words before comparing throughput.

```sh
pinch64 cartridge run --fields 4 --until-memory 0x300000:0000040000000003 \
  --format json rsp-status.z64
```

For `rsp-signal`, the CPU sets SIG0 before releasing the RSP. The RSP
stores its first status word. Each BNE tests the masked previous sample
before its delay slot reads SP_STATUS again. The CPU sums 1 through
4,096, publishes the sum, then clears SIG0 and sets SIG1. The RSP leaves
the loop, stores the last sample and breaks. Expect four big-endian words
at `0x300000` in order.

| First RSP read | Final RSP read | CPU read after BREAK | CPU sum |
|---|---|---|---|
| SIG0 (0x80) | SIG1 (0x100) | SIG1, BROKE and HALT (0x103) | 0x800800 |

```sh
for blocks in 0 1; do
  PINCH64_NATIVE_RSP=$blocks pinch64 cartridge run --fields 4 --format json \
    --rsp-block-stats --until-memory 0x300000:00000080000001000000010300800800 \
    --memory 0x300000:16 rsp-signal.z64
done
```

Build with `native-rsp`. Require the marker, equal guest reports and
equal total RSP issues. Check that generated issues account for the
polling loop with blocks enabled.

The two `rsp-call` workloads run 4,096 increments per task. Each poll
issues nine instructions including JAL, JR and their slots. The fourth
instruction reads SP_STATUS and costs another 21–22 clocks. The next
JR is independent, so a warm lap takes 30–31 clocks. The caller copies
the count, the final status and a running call counter to `0x300000`.
Check the first two words and compare all twelve bytes across builds
with the same guest timing. A timing change can move the
last call relative to BREAK. The counter stays zero in `rsp-call`. In
`rsp-call-live` the branch slot increments it on every call, including
the one that sees HALT. Dropping even a taken slot changes this result.

```sh
for image in rsp-call rsp-call-live; do
  pinch64 cartridge run --fields 4 --memory 0x300000:12 \
    --until-memory 0x300000:0000100000000003 --format json "$image.z64"
done
```

For `rsp-flag`, compare the digest of three big-endian words with
`--memory 0x300000:12`. The first two count timer and VI interrupts as
in `idle`. The third counts returns from the wait after the VI handler
sets the flag. Check that the twelfth VI interrupt wakes the CPU for
the twelfth time before comparing throughput.

```sh
pinch64 cartridge run --fields 14 --until-memory 0x300004:0000000c0000000c \
  --format json rsp-flag.z64
```

### Check WSL clock evidence

[Observed on one WSL host](https://github.com/boburning/pinch64/issues/1264#issuecomment-8143926236),
Linux monotonic advanced about 90% of native Windows performance-counter
(QPC) elapsed time while Linux monotonic raw was near 100%. Earlier
Linux timing claims without agreement were withdrawn. This does not make
raw universally authoritative or establish a fixed correction multiplier.
The opt-in [`cargo xtask bench wsl-clock`](../../crates/pinch64-bench/src/wsl_clock.rs)
brackets an existing timed command using both Linux clocks and native
Windows QPC. It does not change host clock settings,
player clocks, the command, or any CI/release requirement.

On the actual WSL host, with the existing benchmark reservation and
isolated workload, choose a tolerance percent **before** the interval
from the precision needed for the claim. Use trusted Windows interop
(`powershell.exe` on PATH), a new private evidence file outside the checkout,
and keep the workload's own output and other measurement evidence:

```sh
: "${clock_tolerance_percent:?choose the claim-specific tolerance first}"
cargo xtask bench wsl-clock --tolerance-percent "$clock_tolerance_percent" \
  --out "$comparison/clock.json" -- \
  "$comparison/candidate/pinch64" cartridge run --fields 120 --format json \
    "$comparison/compute.z64" > "$comparison/run.json"
```

Choose a command that encloses the actual interval being considered, not
an unrelated clock probe. The wrapper invokes the command once, without a
timeout, and preserves its stdout/stderr. Record its identity, revision,
host, workload and actual interval separately. It does not log arguments,
paths or workload output in the evidence. The report file cannot overwrite
an old one; an interrupted/incomplete JSON is not evidence.

Each PowerShell sample has a 15-second deadline covering output and exit.
A late or unclosed pipe invalidates the sample. An invalid first sample
prevents the workload from starting. This deadline only applies to the
helper. The command still owns its own timeout.

Two native PowerShell reads use high-resolution Windows `Stopwatch` QPC
ticks and frequency, immediately bracketed by Linux `CLOCK_MONOTONIC`
and `CLOCK_MONOTONIC_RAW` marks. Each Linux monotonic reading also brackets
the associated raw reading. For each Linux clock the elapsed between QPC
sample instants lies between the final lower mark minus initial upper mark and
the final upper mark minus initial lower mark, widened by two ns for
integer endpoints. QPC tick difference is widened by two ticks at the
unchanged frequency; divide ticks by Hz for seconds. For each Linux/QPC
comparison the ratio lower bound divides the short Linux elapsed by the
long QPC elapsed, and the upper bound the long by the short. The report
also compares monotonic/raw over the common raw-to-raw interval enclosing
the actual command, using the inner and outer monotonic marks. All bounds
are retained in integer ns or ticks, and ratio percentages as exact
fractions, not rounded values.

`elapsed_bounds` arrays are `[lower, upper]` (inclusive). `ratios` entries
contain `lower_percent`, `upper_percent` and a verdict. Against the chosen
band `100 ± tolerance_percent`, each range must lie wholly within the band
to agree; wholly outside is disagreement, while a range crossing a bound
is uncertain. Overall status is:

- `agree` (exit 0): all three ranges agree and the command exited zero.
- `disagree` (exit 1): at least one range definitively disagrees.
- `invalid` (exit 2): no usable measurement, e.g. malformed/unavailable
  QPC, changed frequency, backward or nonpositive bounds, or command
  failure. Available marks and the actual command `work.exit_status` are
  kept where obtained; the wrapper's exit status is not the target's.
- `uncertain` (exit 3): no definite disagreement, but at least one range
  does not demonstrate agreement within the chosen tolerance.

The QPC interval encloses the command and includes native probe and launch
margins; it is not the command's exact QPC duration. Two ordinary
PowerShell starts can make brackets too wide for short claims. Treat that
as uncertainty, not a reason to pad or retry silently. Agreement is an
aggregate check only: it can miss compensating rate changes, clock jumps
or short stalls within the interval, cannot certify a narrower subwindow,
and does not qualify guest pacing, gameplay or response latency. Even
when raw agrees, do not apply a fixed multiplier or reinterpret the
player's affected monotonic timings as physical wall time. Keep native
Windows [player QPC measurements](#measure-a-continuous-installed-windows-interval) separate.
If agreement is not shown, label Linux clock values as clock readings,
not qualifying wall-time evidence.

The public [bounds tests](../../crates/pinch64-bench/src/wsl_clock/bounds/tests.rs)
use authored intervals and the [CLI tests](../../crates/pinch64-bench/tests/clock.rs)
use a Linux stand-in for native QPC. The runner with the actual host reservation
must exercise Windows interop and record the observed bounds for its
own workload before relying on this method there.

### Limit noise on shared hosts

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

### Read paired rounds with their interval

Report a timed comparison with its interval. Put the per-round measurements
of both sides, in one unit, in a JSON file:

```json
{"rounds": [{"baseline": 5.51, "candidate": 5.84}, {"baseline": 5.90, "candidate": 5.60}, {"baseline": 5.75, "candidate": 5.65}]}
```

```sh
cargo xtask bench paired-ratio rounds.json --threshold 1.02 \
  --control same-build.json --resolve 1.03
```

The ratio is baseline over candidate, so above 1 means the candidate is
cheaper. The reader gives the geometric mean of the per-round ratios with a
two-sided 95% t interval, the method of the
[base runtime gate](../../docs/audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime).
It needs three to 10,000 rounds. Rounds are taken as independent pairs. The
reader cannot check their order, their host, that both sides did equal work
or that the rounds were planned before the run. An independent recomputation
uses its own code, not this reader.

`--threshold` describes where the interval lies against a ratio:

- `reached`: the whole interval is at or above it.
- `not_reached`: the whole interval is below it.
- `undecided`: the interval contains it. `estimate_needed_to_reach` shows how
  large the estimate would have to be for this spread and round count to
  reach the threshold.

These words describe the interval. The rule declared for the experiment
decides what follows from them. D33 reads a threshold
"[on the estimate with its interval, not only on the interval's lower end](../../docs/DECISIONS.md#december-28-speed-direction-for-native-builds)".
Decide the number of rounds before the run. Adding rounds after seeing a
result needs its own declaration, and the first result stays.

`--control` reads a second file in which both sides ran the same build. If
its interval does not contain 1, the host or the order of runs biases the
comparison. Without `--control` the report has a `no_control` field, and
standard error repeats it: no same-build control was read, so a bias of the
host or of the order of runs cannot be told apart from a difference.

`smallest_difference_from_one` is always in the report. Its `above` is the
half-width of the interval and its `below` is the reciprocal. The interval
leaves out 1 only when the estimate is past one of them. These rounds at
this spread cannot show a ratio nearer to 1 as a difference. A true ratio of
exactly that size passes it in only about half of such runs. When a
declaration says what its rounds can show, quote this field from an earlier
run of the same comparison, or `control.half_width` from a control file. [#2475](https://github.com/boburning/pinch64/issues/2475) recorded a
missing control and a missing statement of this value as its own slips.

`--resolve 1.03` reports how many rounds this spread needs for an
interval no wider than a factor of 1.03 each way, which helps to choose the
round count for a later declaration.

Exit 0 means the rounds were read and says nothing about the threshold.
Exit 2 means they could not be used. The reading is for the host and
workload that were measured.

### Count instructions before a device run

On Linux, a count of host instructions is a first filter for a speed idea
before anyone books a Steam Deck. On a noisy shared host it still repeats to
within a few instructions. Install Valgrind from the distribution (3.22 was
used here), then count both [build copies](#compare-builds). Raise `--fields`
until the scene does the work the change is about.

```sh
for label in base candidate; do
  valgrind --tool=callgrind --smc-check=all-non-file \
    --toggle-collect='*run_field_observing_exceptions*' \
    --callgrind-out-file="$comparison/$label.callgrind" \
    "$comparison/$label/pinch64" cartridge run --fast --fields 60 \
    "$comparison/compute.z64" --format json > "$comparison/$label.json"
done
cmp "$comparison/base.json" "$comparison/candidate.json" &&
grep -H '^summary:' "$comparison"/*.callgrind
```

Read the counts only if the reports are equal. Otherwise the builds may have
done different guest work. The toggle limits the count to emulating fields.
A summary of 0 means that the function was renamed or inlined, or that the
build has no symbols. The count includes the fields from power-on. To leave
them out, count a shorter run as well and subtract it. A count takes 40 to 80
times as long as the run itself. Counts of retail cartridges follow the rules
for [retail output](#limit-noise-on-shared-hosts).

[Four ideas with Steam Deck results](https://github.com/boburning/pinch64/issues/2534#issuecomment-8230830927)
were counted afterwards, mostly over 300 undrawn fields of play in a few games:

- The Deck showed 0.2 to 1.2 times the counted saving, about half in the
  middle. A second Deck record of one idea reaches 2 times. Measure on the
  device before claiming a gain.
- Differences of more than 3 points on the Deck came out in the right order,
  but almost all of those pairs involved the same two large gains.
- Two ideas that were equal on the Deck differed by a factor of two in the
  instructions they saved, so do not choose between close ideas this way.
- A count says nothing about branch prediction, memory layout or waiting.
  A cycle estimate from Callgrind's cache and branch events (`--cache-sim`,
  `--branch-sim`) predicted losses for two interpreter ideas that gained on
  the Deck, so it is not a better guide.
- Public images can show a larger saving than games. One idea counted as 0.885
  on `compute.z64` and 0.93 to 0.95 in play.
- No idea that lost on the Deck, or whose count hardly changed, was available.
  Skipping the device for a change that is meant to do less work, but hardly
  lowers the count, is therefore a judgment.

### Classify where fetched code came from

From the repository root, `cargo xtask program --help` lists the offline
preparation and analysis commands. They use [`pinch64-program`](../../crates/pinch64-program/src/lib.rs)
without building the emulator. Build the indicated headless binaries
separately for guest runs. `cargo test --locked -p pinch64-program` runs
the authored parser, generator and process controls. Keep private inputs,
reports, dumps and work directories outside the checkout.

`cartridge run --code-record FILE` lists the instruction-cache lines a run
fetched and the cartridge loads before them
([TESTING.md](../../docs/TESTING.md#code-recording)). `code-origin` compares the
record with the image that was run and prints counts (and, with stores,
guest PCs) but no game bytes.

```sh
target/release/pinch64 cartridge run --render --fields 1200 \
  --code-record "$work/code.jsonl" IMAGE.z64
cargo xtask program code-origin "$work/code.jsonl" IMAGE.z64
```

Use the same big-endian z64 image. Add `--code-stores` to the run to
distinguish matching bytes from recorded cartridge origins. For example,
a CPU store of the same value after a PI copy leaves a line
`loaded_verbatim` but clears the origin of the word it touches. In the
opposite order the word can name both the store and the cartridge address.

When the lines have `rom` entries the report adds a `rom` summary.
`words` counts named words across line entries. `complete_lines` counts
entries with all eight words named and `partial_lines` those with one
to seven. `versions` counts distinct pairs of physical line address and
bytes. `image_versions` counts those with all eight origins in **one**
entry, even if different loads supplied the words. Compare that count
with `code_replay_out.image_versions` on a successful export **without**
a replay range. A replay takes precedence over the image.

The tool checks each named word against four bytes at its recorded
address. It rejects mismatches and mixed records with origins on only
some lines. Older records without `rom` omit the summary. This check
cannot identify the whole image or recover missing observations.
A restore forgets origins for future fills until new copies arrive.

With `--code-stores` the report includes `stores`, which ranks producer
store PCs by words written and counts lines with a store for every
word in each class. It also adds
`inputs`, which groups producer store PCs into routines and lists the
cartridge extents that loads near each routine read. That link is a
heuristic: PCs within `--window` bytes (default `0x100`) count as one
routine, and nothing shows that a read value reached a store. Extents
can include up to 64 unread bytes between reads, so `span_bytes` is an
upper bound on the bytes read. Keep the
record with other private game data. Report only authorized aggregate counts. They cannot identify
the cause of a changed line. A rewrite, a fetch during the transfer
and a canceled transfer can look alike. Dropped entries or a restore to
an earlier tick leave the evidence incomplete.

The tool processes loads and fetches in guest time order. Loads at the
same tick keep their record order and precede fetches. Each load replaces
only the range it covers. For each byte use the last covering load up to
the fetch. A load from a save chip or extending past the image hides
earlier image bytes. The PI can shift or skip data at an RDRAM address
that is not 8-byte aligned. The tool conservatively treats that range and
the next eight bytes as uncovered. An aligned odd request writes one
extra byte if it is at least 127 bytes long or crosses a 2 KiB row.

| Class | What the record and image show |
| --- | --- |
| `cartridge_direct` | The line was fetched from cartridge ROM space. |
| `loaded_verbatim` | Image loads cover the whole line and all bytes match. |
| `loaded_differs` | Image loads cover the whole line and at least one byte differs. |
| `partly_loaded` | Image loads cover only part of the line. |
| `image_elsewhere` | No coverage. The bytes occur at a 4-byte-aligned offset in the image. |
| `not_in_image` | No coverage and no aligned image match. |

Duplicate observations count separately. See the [classifier](../../crates/pinch64-program/src/origin.rs)
and [cases for overlapping loads, gaps and alignment](../../crates/pinch64-program/tests/origin.rs).

### Measure the share of a run inside a code map

`cartridge run --retire-record FILE` counts the CPU instructions that
retired in a run and the instructions that calls went to
([TESTING.md](../../docs/TESTING.md#retirement-records)). `map-share` reads that record, a
code map and the image the map describes. It prints the share of the
retired instructions that lie inside mapped functions.

```sh
target/release/pinch64 cartridge run --render --route "$work/play.route" \
  --fields 20000 --retire-from 600 --retire-record "$work/retire.json" IMAGE.z64
cargo xtask program map-share "$work/retire.json" MAP.toml IMAGE.z64
```

The map is in N64Recomp's symbol-file format, as `Context::from_symbol_file`
reads it in `src/config.cpp` at commit
`598ce2080004a5672d604dceadbda436045307b7`. Each `[[section]]` has `name`,
`rom`, `vram` and `size`, a `functions` array whose entries have `name`,
`vram` and `size`, and an optional `relocs` array whose entries have `type`,
`vram` and `target_vram`. Inline arrays, as N64Recomp's `--dump-context`
writes them, and `[[section.functions]]` tables read the same. The planner,
builder and both scorers use the [same Rust reader](../../crates/pinch64-program/src/map.rs).

The measure serves gate A1 of the
[native builds proposal](../../docs/audits/2026-12-22-native-builds-proposal.md).
These three rules are interpretations of that gate. Its owner accepted
them on December 25, 2026, as [recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8052574491).

- **Content.** A retired instruction is a pair of PC and word. It lies
  inside a function only if the function's range holds the PC and the image
  holds that word at `rom + (PC - section vram)`. Two overlays at one
  address are told apart this way. A relocation of the section at the
  instruction's address lets one field differ, and only on an instruction
  kind that carries that field in MIPS III:
  - `R_MIPS_26`: the low 26 bits of `j` and `jal`.
  - `R_MIPS_HI16`: the low 16 bits of `lui`.
  - `R_MIPS_LO16`: the low 16 bits of `addiu` and `ori`, which form the low
    half of an address after a `lui`, and of the loads and stores, whose
    displacement is that half: `lb`, `lbu`, `lh`, `lhu`, `lw`, `lwu`, `lwl`,
    `lwr`, `ld`, `ldl`, `ldr`, `sb`, `sh`, `sw`, `swl`, `swr`, `sd`, `sdl`,
    `sdr`, `lwc1`, `ldc1`, `swc1` and `sdc1`. `addi`, `daddiu`, `slti`,
    `andi`, `xori`, `cache`, `ll` and `sc` are left out: compilers for this
    machine do not form an address half with them.
  - `R_MIPS_32` rewrites a whole word, so no bit can be checked. An
    instruction under one gets no credit, even when the image holds its
    word.

  A relocation on any other instruction, or with a difference outside its
  field, gives no credit. Those retirements are counted as
  `relocation_unverified`. Instructions that matched through a relocation
  stay in the share, because a relocated `jal` is real code.
  `inside_masked` counts them and `share_exact` is the share without them,
  so a reader sees how much rests on relocations.
  `masked_changes_verdict` is `true` when `share_exact` and `share` fall
  on different sides of the threshold. Like `idle_changes_verdict`, it
  is computed for an `unscored` result too.
- **Idle.** An instruction of an idle lap that the machine passed without
  running it did not retire. It is in neither part of `share`. Which laps
  are passed is a choice of the host, so the rule can raise a share.
  `share_with_idle` adds the record's `idle_skipped` to the total. A
  version 2 record says at which address the machine stood when it
  passed each lap, in `idle`. Those laps go to the part inside where
  every instruction that retired stepped at that address is inside, and
  `idle_inside` counts them. The address is one in the idle code, not
  that of each instruction passed, so `share_with_idle` is an estimate
  and neither bound. A poll loop can call a routine, and a lap placed
  inside by its loop's address can then hold instructions that no
  function covers. A loop that starts with padding is placed at its
  first padding word, which steps only when a window is declined. If it
  never retired stepped in the counted requests, its laps count
  outside. A version 1 record places none, whatever it holds:
  `idle_placed` is `false` and the share is a lower bound. `idle_changes_verdict` is `true` when
  `share_with_idle` and `share` fall on different sides of the
  threshold. The verdict goes by `share` alone.
- **Call target.** A function counts for nothing when a recorded call
  target lies after its first instruction and inside its range, the
  instruction that retired at the target is the function's code, and at
  least one retired instruction is credited to the function. The owner
  accepted this reading later on December 25
  ([#1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8070765562)).
  Before it, the address alone decided. The instruction is the function's
  code when the image holds its word there, or when a relocation that the
  map states there lets the word differ. A stated relocation counts even
  where it verifies no bit: the map says that the bytes vary. A map cannot
  keep a function by leaving out a relocation either. The function's
  bytes also count when they differ from the instruction only in a field
  that some relocation type could cover on that instruction kind, stated
  or not. A section without bytes at the target is not hit, whatever relocation
  the map states there. Where two
  overlays share an address, a target inside one excludes the other's
  function only when the two hold the same code there by this test. So a
  `lui`, an `addiu`, an `ori`, a jump, a load or a store that differs only
  in its address field still excludes both. The function's retired
  instructions stay in the total. A linking branch to the word after its
  own delay slot is a call, so a function that uses one to read the PC is
  excluded. A call that retired before `--retire-from` is not recorded.

Known limits, for the owner:

- **Bytes that differ at a call's target keep the function.** A map whose
  section holds another word at the target, outside any relocation field,
  is not excluded by a call that went there. It loses that one word and
  keeps the rest of the function. On a cartridge this needs a second copy of the function
  that differs at the target, and the map's author cannot make one. A
  derived image can be made so, and its digests have to be checked
  against a rebuild from its recipe.
- **A map of one-word functions passes.** No call target lies after the
  first instruction of a function that has only one. This is inherent in
  A1's share as worded. The map's worth for gate A2 is what catches it.
  `functions` prints `smallest_bytes` and `median_bytes` (the lower middle
  size) so that such a map is visible.
- **The map and its relocations are not verified.** They come from whoever
  made the map. A scored A1 result needs the image and the relocations
  verified independently. This reader does not do that.
- **Only the image the run loaded is scored.** When the image's SHA-256 is
  not the record's `cartridge_sha256`, the counts are printed, `image` is
  `other`, the verdict is `unscored` and the exit status is 3.
  `--derived-image` gives a verdict for such an image, such as a
  decompressed one, and marks the output `image: derived, unverified`.
  Nothing checks how the image was derived.

The output is one JSON object, `pinch64-map-share` version 3. Version 2
had the same members and excluded a function by a call target's address
alone, so its `excluded` counts and its shares are not comparable. Version 1
had no `idle_inside` and no `idle_placed`, and its `share_with_idle` put
every idle lap outside. It holds
counts only: `retired`, `inside`, `inside_masked`, `idle_skipped`,
`idle_inside`, and each of `share`,
`share_exact` and `share_with_idle` as an exact fraction and as a
percentage rounded down to four places. `outside` says where the rest
went. `uncovered` had no function over the PC. `other_bytes` had a function
over the PC and another word, or no word, in the image there.
`relocation_unverified` is described above. `excluded` lay only inside
excluded functions. `functions` counts those `mapped`, those `reached`
(credited with at least one retired instruction) and those `excluded`.
`verdict` is `pass` when `share` is at least `--threshold PERCENT`
(default 95), compared exactly. The exit status is 0 for a pass, 1 for a
fail, 2 for usage or an input that cannot be scored and 3 for `unscored`.

Other choices:

- A section without `rom`, and an offset past the end of the image, supply
  no word. Instructions there count as `other_bytes`.
- A function of size 0 is mapped and holds nothing.
- Two functions of one section that overlap are refused. A small function
  over an excluded one would keep the credit that the exclusion takes away.
- Two relocations at one address are refused.
- Two sections with the same bytes at one address count an instruction
  once. A call target there excludes the functions of both, because its
  instruction is the code of both.
- The image is read big-endian (z64). A byte-swapped or little-endian
  cartridge image is refused.
- A record that counts no instruction, or has no `idle_skipped`, is refused.
  So is a version 2 record whose `idle` does not add up to it.
- The tool refuses a relocation type that N64Recomp does not read, a
  function that is not word aligned and a function outside its section.

`--ranges N` (off by default) adds `largest_outside`: the N runs of
adjacent addresses outside the map with the most retirements, each with
its `reason`. That list names guest addresses. Messages never repeat a
path, a section name or a function name. Keep the record, the map, the
image and the output of a private game private, and report only
authorized counts.

The public control is
[`cartridge_run/retire.rs`](../../crates/pinch64-headless/tests/cartridge_run/retire.rs).
Its authored guest calls two functions a known number of times, loads
two overlays over one address and links one `jal` that the image holds
unlinked. The test derives the counts from the listing and scores eight
maps. One has the right relocation. Others omit it, use a full-word
relocation, or claim the wrong overlay under full-word relocations.

### Write a native function plan

[`native-plan`](../../crates/pinch64-program/src/map.rs)
uses the [same map reader](#measure-the-share-of-a-run-inside-a-code-map).
Give it the big-endian image the map's `rom` offsets refer to, including
any [derived segments](#derive-an-image-from-guest-memory). Choose a new
output path in a private directory.

```sh
cargo xtask program native-plan MAP.toml IMAGE.z64 "$work/plan"
cargo test --locked -p pinch64-program --test commands
```

Each line gives a hexadecimal function address, a space and comma-separated
words. A suffix marks bits a relocation may change. `h` allows the low 16
bits, `j` the low 26 and `x` the whole word. An instruction without the
required field keeps its exact word. Identical lines appear once. Different
versions at the same address keep separate lines.

The JSON counts `functions` and `words` written, plus `outside_image` for
nonempty functions missing any bytes. Empty functions are skipped. Keep
the plan private because it contains game code.

### Compile a native function plan

On Linux x86-64 with Clang on `PATH`, use the separate
[`pinch64-hybrid` binary](../../research/pinch64-hybrid/src/main.rs) to
compile the plan. Run from the checkout root. Supply a **new** directory
inside an existing private work area. Keep it private along with the plan.
Both the manifests and the generated libraries contain game code.

```sh
cargo run --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- \
  cartridge native-build "$work/plan" "$work/functions"
```

The compiler accepts eight-digit hexadecimal addresses and words, aligned
functions and the relocation fields above. It compiles functions wholly
inside KSEG0, the KSEG1 alias of possible RDRAM (`a0000000` through
`a07fffff`), or TLB space (below `80000000` or from `c0000000`).
Direct entries check installed memory and read permissions through the
actual segment. Fast 7 charges the same instruction line fills through
either alias. Exact steps retain their bus costs.
The JSON `functions` and `words` totals include all three kinds and
`mapped_functions` counts the TLB kind. When `left_out` is nonzero,
`left_out_by_reason` splits it by `kseg1_outside_rdram` (including SP
memory and cartridge ROM), `segment_crossing` (different address rules)
and `kuseg_end` (sign-extending the next PC would hide a fault). A mapped
function becomes one entry for each 4 KiB page, because neighboring pages
can lie apart in RAM. Each entry checks the live translation and the bytes
there. A malformed line or a plan with nothing to compile fails before
creating output. `libraries` counts batches compiled for x86-64-v2. A long
function can span several entries. Two variants count separately in the input totals but share
an entry when the entire part has the same address, words and relocation masks.

The version subdirectory identifies the generator, flags, headers, timing
profile and Clang version output. Its `profile` records `fast 7`, the same
name and version as the interpreted machine. The `index` lists the SHA-256
of the complete plan and then the library names without extensions. Each
`.functions` file records the version, the words for each exported function in order
(`F0`, `F1`, …) and the SHA-256 of its `.so`. A failed build may leave
intermediate files. Only a complete build publishes the index. Use a new
directory for each attempt, even after a failure.

One Clang runs per available processor, each on up to 8,000 words and
with about 300 MB. The output doesn't depend on their number. Limit it
with `taskset`.

The command never loads the output. These are local research files and
the hashes establish no trust in outside code. Ordinary
`cargo run -p pinch64-headless` still selects `pinch64`. The Linux x86-64
`hybrid` feature also needs Clang at build time for the
[CPU](#check-the-headless-cpu-interpreter) and
[RSP](#check-the-headless-rsp-interpreter) interpreters.
It includes [Cranelift for the RSP](#check-compiled-rsp-regions).

To run the compiler checks with the authored test image, install
`readelf` (GNU binutils) and use the same Clang environment on an
x86-64-v2 host. The first command also runs the
[instruction comparison](#compare-cpu-instructions-across-engines)
with freshly compiled guest functions.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid
CARGO_PROFILE_TEST_OPT_LEVEL=1 cargo build --locked --profile test -p pinch64-headless --features hybrid --bin pinch64-hybrid
cargo test --locked -p pinch64-program --test native -- build:: --ignored --test-threads 1
```

### Load fresh CPU functions

On Linux x86-64-v2, the [research library](../../research/pinch64-hybrid/src/compile.rs)
can prepare a plan for this process. Use a trusted Clang installation,
system libraries and temporary root. Loading requires Linux file seals,
executable memory files and access to `/proc/self/fd`.

```sh
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml --lib
```

`compile::Prepared::compile` takes plan text. It creates its own private
build and keeps the expected records in memory. It checks the complete
index, profile, manifests and libraries, removes the temporary build and
passes the verified bytes to the [loader](../../research/pinch64-hybrid/src/ffi/loader.rs).
There is no path for importing earlier builds. A missing entry or rejected
module fails preparation of the whole set. The interpreter remains available.

The [build tests](../../research/pinch64-hybrid/src/compile/tests.rs)
replace a library and its digest together. The [execution test](../../research/pinch64-hybrid/src/ffi/loader/tests.rs)
runs distinct `F0` entries from two batches and from concurrent builds.
Keep each sealed image and library handle alive with its functions.
Closing a library can leave its code resident. The loader skips occupied
descriptor paths and checks a build-specific symbol on the handle before
accepting any entry. Even a previous build of the same plan must fail
that identity check.

### Run mixed CPU bursts

Use the [same Linux host](#load-fresh-cpu-functions) to exercise the
[dispatcher](../../research/pinch64-hybrid/src/ffi/loader/dispatch.rs)
with [authored guests](../../research/pinch64-hybrid/src/cpu_tests/dispatch.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cpu_tests::dispatch::
```

`Interpreter::with_functions` takes the RAM size and a shared `Prepared`
build. Each machine indexes the parts that fit entirely in its RAM. Each
entry requires an aligned, sign-extended PC, a readable translation of every
page through the executing segment and a match for every fixed bit of the
part. A page waiting
for drawing stays with the interpreter, which requests publication only
when needed. Call `invalidate` after mapping or permission changes, as
for an interpreted burst.

A store to a prepared physical line stops generated code after the store
retires, even through an alias or in a slot. Entry always checks the words
again. A missing part or an unknown word takes a normal live step, including
waits and any slot. A single step or a pending slot runs in the interpreter.

`Report::retired` counts all completed words in the burst. Its
`native.retired` subset counts only words executed by compiled code.
`native.by_word` counts the part of that subset checked one word at a time.
A call can retire nothing. On a request for a reference step,
`native.step_inside` identifies a PC covered by a matching part. Only
the caller knows whether that step went on to retire.

### Compare CPU instructions across engines

On Linux x86-64-v2 with Clang, run the same [public
cases](../../research/pinch64-hybrid/src/kernel_tests/words.rs) through the
[C interpreter and loaded functions](../../research/pinch64-hybrid/src/kernel_tests/loaded.rs)
and the [Rust fast burst](../../research/pinch64-hybrid/machine/src/word_tests.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid kernel_tests::loaded:: -- --show-output
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml -p pinch64-hybrid-machine --lib word_tests:: -- --show-output
```

Each line names the engine, instruction word, case, retirement or refusal,
and outcome. The C interpreter runs both its normal burst and its single
step. The dispatcher runs the same cases with a fresh plan, checking
that each matching entry was actually called. The exact CPU executes the
setup and the word separately. The tests compare registers, PC and memory
effects before any fallback.
For CACHE a guest load fills a clean data line. Hit Invalidate D must
remove it and every unlisted selector must leave it in place.

| Outcome | Cases | What the burst must do |
| --- | ---: | --- |
| Matched | 19 | Retire with the exact result, including mixed-width shifts and products. |
| ExactStep | 4 | Leave a division untouched for the exact CPU to complete. |
| Exception | 3 | Refuse before overflow, reserved instruction or enabled Inexact delivery. |
| Unsupported | 20 | Refuse the unresolved division and 19 unlisted CACHE selectors that the exact CPU refuses. |
| InexactOmitted | 2 | C2 and the fast engine omit newly raised disabled Inexact on ADD.S. Preserve an earlier sticky flag and match the rounded result. |

The [test process](../../research/pinch64-hybrid/src/kernel_tests/word_probe.c)
links only a fresh library of authored one-word functions. As a negative
control it executes SRL in place of SRA and requires the comparison to
reject the truncated result. This checks those functions directly.
Cartridge dispatch, full guest timing and gameplay need separate evidence.

### Check retirement in generated CPU functions

The [probe](../../research/pinch64-hybrid/src/native/tests/retirement.c) runs
[authored functions](../../research/pinch64-hybrid/src/native/tests.rs)
and the C interpreter from the same initial state. Run the
[research library tests](#load-fresh-cpu-functions) on Linux x86-64-v2,
or just this comparison with Rust and Clang on Linux
x86-64 or Arm64.

```sh
(
  set -eu
  cd research/pinch64-hybrid/src
  work=$(mktemp -d)
  trap 'rm -f "$work/functions" && rmdir "$work"' EXIT
  printf '%s\n' 'mod native;' 'mod region;' |
    rustc --edition 2024 --test - -o "$work/functions"
  "$work/functions" --exact native::tests::whole_functions_match_the_interpreter_at_retirement
)
```

Check the full PC and pending slot before any fallback, registers, RAM,
hidden bits, written pages, line records, waits and time left. The two
paths [share instruction behavior](../../research/pinch64-hybrid/csrc/sem.h),
so the probe also checks explicit outcomes. For example, a displacement of
−258 words from `0xffffffff80000400` adds −1,032 bytes to the address of
the slot. Both the completed branch and a pending slot must keep
`0xffffffff7ffffffc`. An untaken BLTZALL still writes the link, with no
[slot retirement](../../docs/REFERENCE_DIAGNOSTICS.md).

The [function helpers](../../research/pinch64-hybrid/csrc/native.h) count
only completed words. `stepped` counts the subset executed by generated
code that checks time one word at a time. A reference step happens outside
that code. Only one request to publish deferred data may precede a retry.
A store that invalidates code must stop the function before another word.

The probe supplies readable KSEG0 code matching the fixed bits of each
plan. It exercises halfword and jump relocations, an unknown word and a
missing slot. [Mixed bursts](#run-mixed-cpu-bursts) check live selection,
mappings and code changes separately. Running this probe on Arm64 covers
generated CPU functions only.

### Check the headless CPU interpreter

On Linux x86-64 with `clang` on `PATH`, test the
[C and Rust context](../../research/pinch64-hybrid/src/ffi.rs) and the
[word interpreter](../../research/pinch64-hybrid/csrc/interp.c) from the checkout root.
The library has its own manifest and lock. The headless tests use the
workspace lock and the separate `hybrid` target.

```sh
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml --lib -- --exact ffi::checks_every_context_field_against_c
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cpu_tests:: -- --skip cpu_tests::timing::
```

The [tests](../../research/pinch64-hybrid/src/cpu_tests.rs) supply synthetic
words and compare the public M0 integer program with the reference machine
after each instruction and at the end of one burst. Compare PC, pending slot,
registers and output bytes. Check time separately under the
[research contract](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/README.md#contract).

- The budget pays for words, cache line fills and stalls. A final fill,
  stall or delay slot can take the balance below zero. A single step leaves a
  live slot pending and omits the wait for the following word.
- CPU memory is coherent. The caches record charges, and the interpreter
  fetches the current bytes. After a restore or mapping or permission change,
  invalidate the translations. The caller supplies any deferred access check.
- A refused word stays at PC for the reference step. If the branch already
  ran, the live slot carries its branch and resume addresses. A request to
  publish deferred output leaves that access for retry.
- Fast rounding requires COP1, round to nearest and the Inexact exception
  disabled. This contract omits new Inexact flags and causes. A count of
  FCSR reads with a caller-reported omission cannot detect other omissions.

### Check the headless RSP interpreter

On Linux x86-64 with Clang and SSE4.1, check the
[RSP context](../../research/pinch64-hybrid/src/rsp/ffi.rs) and
[live IMEM interpreter](../../research/pinch64-hybrid/csrc/rsp_interp.c).

```sh
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml --lib
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid rsp_tests::
```

The [synthetic cases](../../research/pinch64-hybrid/src/rsp_tests.rs) include
fixed arithmetic and transfer results. The
[reference comparison](../../research/pinch64-hybrid/src/rsp_tests/reference.rs)
loads the same words through the ordinary SP interface. It compares PC, DMEM,
scalar and vector registers, accumulator slices, flags and divider output
after one burst and after splitting the sequence across calls.

- [`rsp::Burst`](../../research/pinch64-hybrid/src/rsp.rs) counts retired
  words. A short count leaves the refused word at PC. Preserve the resume
  address and branch outcome across a delay slot, even on fallthrough.
- The caller owns the arrays and latches. Keep IMEM and device state stable
  during the call. The next call fetches from the current IMEM bytes.
- Supply only stable read values for SP registers 0 through 6. Semaphore
  reads, DPC, COP0 writes, BREAK and single-step mode need the caller.
  No guest clocks or device work advance here.

### Check compiled RSP regions

On the same host, allow local JIT execution. The RSP command above
includes the [region tests](../../research/pinch64-hybrid/src/rsp_tests/regions.rs).
To run just the comparison with the ordinary SP readback and C interpreter,
use

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid rsp_tests::reference::prepared_words_match_each_budget_and_the_reference -- --exact
```

[`rsp::Prepared::compile`](../../research/pinch64-hybrid/src/rsp/ffi/region.rs)
takes 4 KiB of IMEM and aligned entry byte offsets. It follows direct
control flow. A register jump can continue at another supplied entry.
The result owns the image and the generated code for this process.
Withhold preparation by using `Burst::run`. A compilation failure leaves
that path available.

- `Burst::run_prepared` checks all of IMEM on each call. Pending slots,
  a changed image, other entry points and short tails go to the interpreter.
  A block that can run charges its words together. An unknown SP read
  gives back the unretired part, leaving PC and any slot at the read.
- `retired` counts all words run. `region_words` counts the part run in
  the region, including calls to the local C helpers for vector operations
  and transfers. Neither count advances guest time by itself.
- The comparison covers each budget from zero through the program length.
  A final run must complete the program in the region and stop at BREAK.
  Compare the resulting CPU-visible state with the ordinary SP readback.

This diagnostic uses the [trial's region compiler](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-native/src/rsp/region.rs)
with the current packed flags and live interpreter context. It does not
train the ordinary compiler or write an on-disk cache.

### Check guest time for interpreted bursts

On Linux x86-64 with Clang and SSE4.1, run the
[clock tests](../../research/pinch64-hybrid/src/cpu_tests/timing.rs) through
the headless feature. They exercise both interpreters.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cpu_tests::timing::
```

Keep one [clock](../../research/pinch64-hybrid/src/timing.rs) per machine
across requests. The [C2 timing rules](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/research/pinch64-hybrid/README.md#contract)
apply here. Leave the ordinary machine on its own clock.

- After servicing due events, begin a slice with the distance to the next
  edge. The default cap is 3,072 CPU ticks. A short request preserves the
  unused part. A one-unit request still allows a branch and slot to finish
  together. Retry a deferred slot before ending the slice.
- Apply the returned whole CPU ticks. Charge the request only for retired
  words, allowing for the last slot. The clock carries fractions. At default
  costs the public M0 program takes 334 ticks for 69 words, six line fills
  at 44 units each and one wait.
- At synchronization, run the RSP for the whole words due. Each costs three
  half ticks by default. A short count leaves the refused word due. A halted
  RSP catches up without retaining credit.

These calls account for interpreter work only. The caller supplies the
edge, chooses when to synchronize and handles exits. Ending a slice early
for a reference action preserves fractional time and any RSP work due.

### Check the research CPU handoff

On Linux x86-64 with Clang and SSE4.1, run the
[authored kernel tests](../../research/pinch64-hybrid/src/kernel_tests.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid kernel_tests::
```

The [research machine](../../research/pinch64-hybrid/machine/src/kernel.rs)
builds the core modules separately so the interpreter can borrow private live
state. The tests also run an ordinary machine as a control. Each build refuses
the other's snapshot bytes, even with cross-build restore enabled.

- Call `Kernel::take_over` at a word boundary in a 16 KiB kernel test.
  The PC must be a sign-extended 32-bit address that reaches installed
  RAM directly or through a valid TLB entry, in kernel mode with ERL clear.
  Entry checks all valid data tags before writing back cached bytes.
  A refused handoff returns the input machine unchanged. After entry the
  kernel owns the machine and uses coherent RAM with separate timing tags.
- `turn` runs one burst with the default clock costs or gives the reference
  one step. A burst can stop with a pending delay slot. The next turn can
  deliver an exception or retire the refused word. The reference charges
  one tick per retirement in this profile and publishes dirty data before
  observations. Fills and stalls advance time, while Random advances by
  retirements. The reference handles a misaligned jump target or failed
  instruction translation, including in a delay slot. A ready timer
  interrupt precedes the fetch. Even when the target page maps beyond
  installed RAM, a ready interrupt or an alignment fault can be delivered.
  An aligned target there with no pending event still stops the diagnostic.
- [Mapped bursts](../../research/pinch64-hybrid/src/kernel_tests/mapped.rs)
  use the live ASID and check store permission separately. A reference
  TLB write, TLBR or write to EntryHi discards translations and refusals.
  Cache timing still uses the virtual index and physical tag. The tests
  change the instruction page, retry a load after guest refill and clear
  write permission before a delay-slot store.
- Both paths omit newly raised disabled Inexact, preserving an earlier sticky
  flag. Only a reference calculation can report a known omission to the
  interpreter's FCSR read counter. Enabled Inexact takes the reference path.

This is a test interface with no cartridge command or return to ordinary play.

### Check the cartridge CPU handoff

On Linux x86-64 with Clang and SSE4.1, run the
[authored cartridges](../../research/pinch64-hybrid/src/cartridge_tests.rs).
The tests append an in-memory ELF to the public
[production IPL3](../../crates/pinch64-core/tests/fixtures/README.md#libdragon-ipl3-production-image).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::
```

[`CartridgeCpu::request`](../../research/pinch64-hybrid/machine/src/cartridge.rs)
consumes an exact IPL3 machine. Use a fresh machine without observers or
outstanding drawing work. A conflicting engine choice or a different
profile returns the machine unchanged. The
[research build](../../research/pinch64-hybrid/machine/build.rs) checks its
insertion points in a private copy of the scheduler. The ordinary core has
no dependency on this code.

- A request at reset keeps exact execution until a safe RAM boundary. For
  this IPL3 that can be the loader's second stage, before the ELF entry.
  The tests also request the change after loading. Pending stalls and a
  live slot finish first. `takeover` gives the guest time of the change.
  `stats` counts burst retirements and their costs, including prepared CPU
  code if installed. Its first PC can follow a reference step.
- After takeover, the [fast scheduler](../../crates/pinch64-core/src/reference/fast.rs)
  handles slice boundaries, devices and reference steps. A final delay
  slot can exceed a request by one instruction. An idle skip can consume
  budget without a retirement. Check a split at an MFC0 slot against one
  request, including the canonical state and the burst counters.
- The C interpreter uses live memory, the scheduler's timing tags and a
  private translation cache. The guests check dirty writeback, MI register
  accesses, a changed physical page and a store fault after revoking
  permission. Reference COP1 operations follow the same disabled Inexact
  rule as in the kernel diagnostic.

### Run prepared CPU functions on a cartridge

On the [supported Linux host](#load-fresh-cpu-functions) run the
[function guests](../../research/pinch64-hybrid/src/cartridge_tests/functions.rs)
and the [drawing retry](../../research/pinch64-hybrid/src/cartridge_tests/draw.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- \
  cartridge_tests::functions:: cartridge_tests::draw::a_deferred_code_page_
```

On either cartridge request, pass `Some(Arc::new(Prepared::compile(plan)?))`
to `set_cpu_functions` between requests. Use `None` to return to the
interpreter. Both operations start with cold translations. They leave guest
time, timing tags, the current slot and any pending output intact.
The [kernel guest](../../research/pinch64-hybrid/src/cartridge_tests/functions/switching.rs)
handles timer interrupts and system calls outside its built function,
moves data by SP DMA and runs a prepared RSP region. Compare results at
uneven stops, independently computed answers and the complete recording.

A shallow plan can leave functions out. The
[omitted callee](../../research/pinch64-hybrid/src/cartridge_tests/functions/fallback.rs)
runs in the same Fast v7 machine. Its arithmetic runs in the interpreter
and a device read takes a reference step. A timer armed by the caller
can fire in the callee. The guest handler changes the MI masks before
the read, then the callee returns to generated code. Check the actual
retirement paths on both sides, the ordered recording, device-free
replay and continuation from a checkpoint with the timer armed.

Fast v7 sees a guest store to code immediately. If the callee changes
the next target, the old part must fail its word check even after a
successful earlier call. An unsupported word still stops at that word.
This fallback neither changes timing profiles nor transfers state to
the ordinary exact machine.

`cpu_share` partitions retirements since takeover, across all installations.
`compiled` counts words executed by prepared CPU functions and
`interpreted` counts the remaining burst words. `by_word` is a subset
of `compiled`. Count a reference step only if it retires. For
`stepped_inside`, require a matching part immediately before the step,
including direct RDRAM routing, no MI overrides and no read guard on its
pages. This check comes after device synchronization, even when there was
no burst. Other reference retirements count as `stepped_outside`.
Before takeover or if the four counts do not sum to the
[retirement position](#check-the-cartridge-cpu-position), the report is
absent. This includes restoring a checkpoint with earlier retirements.

### Count CPU fallback words

For a local diagnostic, call `CartridgeCpu::start_fallback_record` before
takeover with the prepared functions and a limit of 1 to 262,144 distinct
(PC, word) pairs. Generated dispatch stays active. The count starts at
takeover, which can be in the IPL3 loader. A pending exact slot before
that boundary stays out. Replacing the functions or successfully resetting
or restoring the machine discards the recording.

`finish_fallback_record` returns the private observations once, only if
the three noncompiled paths reconcile separately with `cpu_share`.
It leaves the code installed. Each retirement uses the instruction fetched
before any store, including a live delay slot. A reference step counts
only on success. Annulled slots, faults and unsupported stops contribute
no words. Skipped idle ticks and the budget charged for them are separate.

Only aligned, sign-extended 32-bit PCs become keys. Preserve variants at
one PC separately. Count unrepresentable PCs and missing fetches separately
too. Once full, keep counting retained pairs and count each retirement of
a new pair as dropped. Treat any such loss as partial. Keep these addresses,
words and counts private, outside logs and snapshots. The table includes
slow paths inside prepared code. Deciding which pairs can extend a map
requires the matching image, map and build plan. No call targets or
speed results follow from these counts.

### Check the cartridge RSP interpreter

On the same host, run just the
[SP tasks](../../research/pinch64-hybrid/src/cartridge_tests/rsp.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::rsp::
```

`CartridgeCpu::request_with_rsp` also selects the
[C RSP interpreter](#check-the-headless-rsp-interpreter) at CPU takeover.
It returns the original machine if the host lacks SSE3, SSSE3 or SSE4.1.
Plain `request` keeps the Rust RSP for comparison. It refuses prepared
code and returns `None` for the RSP image and counters.

- The CPU starts tasks through SP registers. One task is already running
  at takeover. Another samples the running PC across all three phases of
  the fast clock, at one word per three half ticks.
- The [bridge](../../research/pinch64-hybrid/machine/src/rsp/rsp.rs) borrows
  live memory and register banks. Compare continuous and split requests,
  including a semaphore read in a JAL slot, a refused jump in either kind
  of slot, vector flags and both divider latches.
- Single steps, BREAK, DPC accesses, the semaphore and SP register writes
  go through the scheduler. Check the SP interrupt in MI and an RSP DMA
  that replaces the next two instructions in IMEM. The CPU reads back the
  result of the outbound DMA from RDRAM.

### Check prepared RSP code in a cartridge

Run the SP tasks above with local JIT execution available. They include
the [preparation and restore cases](../../research/pinch64-hybrid/src/cartridge_tests/rsp/regions.rs).
Also check the [interrupt at a device read](../../research/pinch64-hybrid/src/cartridge_tests/events.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- cartridge_tests::rsp:: cartridge_tests::events::an_sp_interrupt_precedes_the_device_read_that_discovers_it
```

After `request_with_rsp`, the [host](../../research/pinch64-hybrid/machine/src/cartridge.rs)
can copy `rsp_imem()` between requests, [compile a region](#check-compiled-rsp-regions)
for chosen entries and call `set_rsp_region(Some(code))` when ready.
One region belongs to the session. The host can replace it or withdraw it
with `None`. A compilation failure leaves the interpreter available.
The guest never starts a compilation.

- Check the three half ticks per SP word with code available early, late,
  withdrawn or absent. A CPU budget cut within a slice can leave the SP
  behind. A device read brings it up to date before sampling.
- `rsp_retired` counts C interpreter words. `rsp_region_words` counts words
  retired inside the region, including its vector helper calls. Both exclude
  reference steps and skipped poll laps. The scheduler charges the two paths
  at the same rate.
- Every entry checks the full live image, even after DMA or a late delivery
  across restore. A changed image runs in the interpreter. Compare an IMEM
  change after the first word at the same PC, and require generated execution
  when the prepared image returns.

### Check cartridge drawing and retry

On the same host, run the
[drawing guests](../../research/pinch64-hybrid/src/cartridge_tests/draw.rs).
Their test host supplies the known effects of the submitted fills and
texture load. The command needs no renderer or graphics device.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::draw::
```

Both [cartridge diagnostics](../../research/pinch64-hybrid/machine/src/cartridge.rs)
keep the [core drawing contract](../../crates/pinch64-core/src/dp.rs).
Select `RdpOutput::Host` on the machine at reset and choose deferral before
handoff. By default, a transfer requiring a renderer still stops before
it takes effect.

1. At `RdpOutputPending`, borrow the submission with `pending_draw`. To
   observe up-to-date memory at another stop, first call `publish_rdp_output`,
   then check for a pending draw even if publication returned false.
2. Process the whole capture in order, preserving submission boundaries.
   Read the input bytes and hidden bits through the draw. An incomplete
   capture is terminal. Never complete it from a partial list.
3. Call `finish` with the data, hidden writes and any changed texture memory.
   Dropping the borrow or returning invalid writes keeps the same draw
   available. After success resume with the remaining instruction budget.
   Host work advances no guest time.

The guests check the link and resume PC of a blocked load in a call slot,
an overwrite after a texture load, SP DMA waiting for a fill, and successive
RSP and CPU submissions. Compare two deferred fills with immediate drawing
on the ordinary fast engine. Check that a pause between two cache misses
keeps the first fill's cost for the next device catch-up, then compare the
pipe counter and the guest's wait for the DP interrupt.

### Check cartridge continuation

Run the [continuation guests](../../research/pinch64-hybrid/src/cartridge_tests/restore.rs)
and the [drawing cases](../../research/pinch64-hybrid/src/cartridge_tests/draw.rs)
with the other cartridge tests.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::
```

Use `CartridgeCpu::snapshot_bytes` and `restore` only for trusted diagnostic
checkpoints. The bytes start with `pinch64/hybrid-cartridge/v1\0`, followed
by the research machine's [strict snapshot](../../crates/pinch64-core/src/snapshot.rs).
The tag separates the interpreter's Inexact rule from plain machine runs.
The inner checksum detects damage. Restore requires the same source build,
image, compatible hardware, matching Paks and the same RDP output mode.
These bytes have no player interchange or cross-build guarantee.

Publish and finish any outstanding draw first. After restore rebuild any
renderer from `rdp_state`, including texture memory, before running again.
The guest continues in exact boot or in its active slice, with both CPU
and SP slots, physical timing tags and device clocks intact. An active
checkpoint reports its restored tick as `takeover`. The destination keeps
its RSP interpreter and deferral choices. Successful restore and reset
discard prepared CPU and RSP code, host translations and statistics.
Restore rewinds the [CPU position](#check-the-cartridge-cpu-position)
and reset clears it. A refusal
preserves them. As in the [research contract](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-core/src/reference/flat.rs#L282-L293),
count C reads of FCSR after an active restore as possible missed Inexact
observations until the next FCSR write. This changes no guest bits.

For `reset`, supply a fresh exact IPL3 boot of the same image and output
mode, with the intended media and peripherals. The same CPU and RSP request
waits for takeover again. Reset replaces the session, while restore rewinds
the machine including mutable storage. The host owns launch choices,
renderer lifetime and durable storage. Neither operation writes save files.

### Check cartridge interrupts

Run the [interrupt guests](../../research/pinch64-hybrid/src/cartridge_tests/events.rs)
on the same Linux x86-64 host.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::events::
```

Each guest boots through IPL3 and requests takeover at the payload.
Check the handler address, Cause, EPC, guest time and instruction effects
at delivery. Compare the full state with one uninterrupted request on
the ordinary [fast engine](../../docs/ARCHITECTURE.md#fast-engine).

- Write Count and set Compare for the first increment. Check coincident
  event, PC and budget stops before delivery. In a call, distinguish a
  slot that retires with its branch from one left for the reference CPU.
  A separate idle wait checks a caller deadline inside the slice.
- Enabling a pending timer in Status gives one instruction a chance to
  run, even after restore. A Compare write can cancel it. Unmasking a
  pending SP interrupt in the MI ends the slice without that delay.
- When the CPU next touches the SP, service a waiting BREAK interrupt
  before the access. Check the semaphore in the handler. When the CPU
  just loops, compare the next [video line](../../docs/ARCHITECTURE.md#cartridge-video-interface)
  with the 3,072-tick slice limit. Program two line lengths to test both.

### Check the cartridge CPU position

Run the [position guests](../../research/pinch64-hybrid/src/cartridge_tests/position.rs)
alongside the drawing, interrupt, translation and restore cases on Linux x86-64.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid cartridge_tests::
```

`CartridgeCpu::position()` follows the
[bus log contract](https://github.com/boburning/pinch64/blob/35781b487da861ce306771c62aa0811cd43d353a/crates/pinch64-core/src/reference/flat/bus.rs#L6-L10).
It starts at zero at actual takeover and orders events within one run.

- `retired` counts CPU instructions in bursts and the reference steps
  between them. Count a completed delay slot even if it takes the request past
  budget. Exclude annulled slots, idle skips, wait ticks and refused attempts.
  A store that submits a draw has retired. A blocked load counts only after
  the host draws and the load succeeds.
- `faults` counts synchronous exceptions, including fetch faults. The faulting
  instruction contributes no retirement. A watched store that completes
  under EXL contributes one retirement. Delivering the postponed watch or
  an interrupt between instructions advances neither counter.

The research snapshot carries both counts in its active slice. They stay
outside the guest digest. A restore can return to an earlier position,
so a recorder must start a new segment there.

### Check cartridge replay boundaries

Run the [field, slot and fault guests](../../research/pinch64-hybrid/src/cartridge_tests/checkpoint.rs),
[drawing cases](../../research/pinch64-hybrid/src/cartridge_tests/draw.rs)
and [isolated differences](../../research/pinch64-hybrid/machine/src/checkpoint/tests.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- cartridge_tests::checkpoint:: cartridge_tests::draw::
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml -p pinch64-hybrid-machine --lib checkpoint::tests::
```

`CartridgeCpu::run_to_field(budget)` uses the cartridge VI scheduler.
`EventDue` marks the active image start. An earlier stop, such as a
publication request, needs the same handling as for `run`. Subtract what
the request used from the remaining budget, allowing for a delay slot.
When a drawing interrupts a field, finish it and retry the boundary.
Align schedules after VI enable when comparing specific fields. A long
request spanning the enable can still have the previous blank deadline.

`replay_checkpoint()` returns `None` until takeover. After that it samples
the [position](#check-the-cartridge-cpu-position), CPU registers, COP0,
TLB and a SHA-256 hash of every 4 KiB RDRAM page. It reads backing bytes
without drawing. Publish and finish outstanding work first for final pixels.
A CPU store that submitted commands has already retired at the pause.
The observation advances a copy of Random and any pending Wired change
through the remaining tick. An RSP submission or a deferred publication
owes no such tick.

`expected.compare(&observed)` reports both positions, named register
differences and page starts in `rdram_page_offsets`. These byte offsets
follow installed chip order. A guest can remap a chip to another bus
address or leave one unselected without changing its stored bytes.
Keep the values local. The
[CPU comparison](../../research/pinch64-hybrid/machine/src/checkpoint.rs)
omits sampled Cause.IP2–7, guest time, devices, hidden RDRAM, pipeline
stalls and host caches. It includes software interrupts, both pending
Wired stages and the address and direction of a postponed watch.
For whole-machine continuation use a [snapshot](#check-cartridge-continuation).
Matching checkpoints alone cannot detect a write undone between them
or establish the identity and completeness of a recording.

### Record research cartridge CPU inputs

Run the [device guests](../../research/pinch64-hybrid/src/cartridge_tests/bus.rs),
[identity and I/O controls](../../research/pinch64-hybrid/src/cartridge_tests/bus/identity.rs)
and [start and checkpoint readback](../../research/pinch64-hybrid/machine/src/bus/stream/tests.rs).

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- cartridge_tests::bus:: cartridge_tests::events::bus_ cartridge_tests::draw::bus_ cartridge_tests::position:: cartridge_tests::checkpoint::
cargo test --locked --manifest-path research/pinch64-hybrid/Cargo.toml -p pinch64-hybrid-machine --lib -- bus::stream::tests::
```

Call `CartridgeCpu::start_bus_log` with a private writer. The first
segment starts at takeover or immediately on an active CPU. It contains
CPU state and all installed RDRAM. **Treat the entire stream as private
guest data.** Keep it, the identity and any traces outside Git. Use
trusted inputs from the same build. Recording covers the Fast v7
profile after takeover. Use `Engine::Fast.timing_profile()` for its costs.
The stream omits the exact boot interval.

Each start in the private v2 stream carries the [recording contract](../../research/pinch64-hybrid/machine/src/bus/timing.rs).
So does the separate receipt. Its `contract.timing` names the profile,
version and fixed costs from the live engine. `contract.drawing_percent`
is 100. All starts must match this one contract, including starts after
restore or reset. Both readers check the timing before using each start.
The interval and stream digests cover it. Re-record older inputs with
the same build you will replay them on.

Each [event](../../research/pinch64-hybrid/machine/src/bus.rs) carries
the position before the CPU operation. Check device commands against
their original operands. Distinguish these from device replies and
writes to installed memory. Adjacent or overlapping writes between CPU
observations can combine. A synchronous fault advances the fault count.
Interrupts and postponed watch delivery arrive between steps.

An access can stop after latching a watch under EXL or setting Status.TS
on multiple TLB matches. Neither counter advances. Check the first effect
and any external instruction fetch that produced it. An uncompleted store
must stay out of the log. A repeated pause adds no second latch. A later
retry can fetch again. A refusal with no architectural effect contributes
no provisional inputs.

Request `checkpoint_bus_log()` at a boundary such as a VI field.
It records CPU state, SHA-256 digests of changed 4 KiB pages and the
preceding interval digest. Successful reset and restore end the active
segment. An active restore starts another immediately. A return to exact
boot waits for takeover. Snapshots carry no writer or stream history.

Call `finish_bus_log()` to close any active segment and flush. A failed
writer or a recording without takeover yields no identity. Keep the
returned `BusIdentity` independently. Its `verify` method checks the
build, frame sequence, interval digests, final position, counts, whole
stream digest and EOF. Its event callback is provisional until verification
succeeds.

### Replay the research CPU without devices

Pass a reader for that recording to [`BusIdentity::replay`](../../research/pinch64-hybrid/machine/src/bus/replay.rs).
The headless command above covers [field and mapping cases](../../research/pinch64-hybrid/src/cartridge_tests/checkpoint.rs)
and [nested faults](../../research/pinch64-hybrid/src/cartridge_tests/position.rs).
The machine command covers [command, position and state failure tests](../../research/pinch64-hybrid/machine/src/bus/stream/tests/replay.rs).

On the [supported Linux host](#load-fresh-cpu-functions), pass the reader
and an `Arc<Prepared>` from `pinch64_hybrid::compile` to
`BusIdentity::replay_with_functions` to run with compiled CPU code. The
reader, checkpoint comparisons, receipt and end checks are the same.
The [replay guests](../../research/pinch64-hybrid/src/cartridge_tests/replay.rs)
include a rewind and a transfer that replaces the next instructions.

```sh
cargo test --locked -p pinch64-headless --features hybrid --bin pinch64-hybrid -- \
  cartridge_tests::replay:: cartridge_tests::functions::a_guest_kernel
```

Start each segment with a fresh CPU and page map, the recorded registers
and the installed RAM image. Only the immutable build is shared between
starts. Check live words at each entry, including after recorded DMA.
Leave room for a branch slot and use single instructions for the final cut. MI Repeat or
Upper can force reference steps even through an apparent idle loop.
Replay the mode changes, including an active mode after a restore.
An ordinary RAM store takes effect at issue. Replay keeps the bytes and
drops the timing reservation with the skipped wait. The sustained-store
guest checks word, doubleword and six-byte transfers across a restore.

Check each recorded fetch and operand at the reference step that requests
it. Compare the full PC, bus address, transfer width and store source
before applying separate backing writes. For COP0 replay the recorded
clock and interrupt lines, checking Random and any write source against
the CPU. The log omits moves of Status that a burst completed. Replay
computes those again. Deliver recorded interrupts and postponed watches
through the CPU's own eligibility checks.

Carry expected page hashes forward from the recorded start and deltas.
Compare every installed page and the [CPU state](#check-cartridge-replay-boundaries)
at every checkpoint. Successful replay returns `ReplayCounts` for the
work actually done over all segments. A rewind can run the same code
twice. A recording made after takeover can omit earlier instructions.
It also omits which cache lines were held, so a guest that uses Index
Load Tag can then read another TagLo. The same holds for a segment
that starts at a restore. Replay reports that as a divergence.

- `compiled` counts only words retired by prepared CPU functions.
- `interpreted` counts other burst words. A cut after each instruction
  can leave every word to the interpreter even with a matching build.
- `stepped` counts retired reference steps, including device accesses.
- `faults` and `checkpoints` count synchronous faults and matched
  checkpoints separately.

Compare replay counts with the recorded final position only for one
segment recorded from takeover. Success requires the same independent
identity and EOF checks as `verify`. A divergence reports the first failing segment and position,
the PC when available, and the input, stop or checkpoint differences.
Keep these diagnostics private with the recording.

This checks a CPU run against its recording. It cannot establish that a
live device supplied the correct data or that two engines agree. The
[public trial](#run-the-public-native-trial) compares the live paths on
one workload. Wider device and performance claims require separate
evidence under [D33](../../docs/DECISIONS.md#december-26-committed-direction).

### Run and replay a cartridge from the research CLI

Use the [Linux x86-64-v2 research setup](#load-fresh-cpu-functions)
and an authored IPL3 cartridge. Set `private` to an existing private
directory and `rom` and `plan` to local paths. Each `--record` directory
must be new. Reserve space for the bus stream and keep all inputs,
reports, identities, logs and diagnostics private.

```sh
umask 077
CARGO_PROFILE_TEST_OPT_LEVEL=1 cargo build --locked --profile test -p pinch64-headless --features hybrid --bin pinch64-hybrid
bin=target/debug/pinch64-hybrid
cargo test --locked -p pinch64-program --test native -- cartridge:: --ignored --test-threads 1
"$bin" cartridge run --fields 2 "$rom" --record "$private/run" > "$private/control.json"
"$bin" cartridge run --fields 2 "$rom" --plan "$plan" > "$private/candidate.json"
"$bin" cartridge bus-replay --identity "$private/run/identity.json" \
  --plan "$plan" "$private/run/bus.log" > "$private/replay.json"
```

Omit `--plan` on either command for the interpreter. Each process with
a plan [builds fresh functions](#run-prepared-cpu-functions-on-a-cartridge).
There is no command to load an existing module. Both live modes use
the same fast timing, full drawing cost and RSP. Between CPU requests
the runner prepares Cranelift code for a newly observed running IMEM
image and keeps it for the next time. Short tasks can finish entirely in
the RSP interpreter. An
unsupported operation stops the command. A failed recording can leave
partial files. Trust only a successful run and its own separate identity
with the same build.

There is no renderer, so a commercial game stops at its first drawing.
Add `--discard-draws` to every run of the comparison to complete drawing
in its guest time without changing memory. The report then has
`draws_discarded`. A game that reads its own pictures can take another
path than it does with a renderer.

`--input SCRIPT`, `--save FILE` and `--expansion-pak` play the cartridge
as the same options of `pinch64 cartridge run` do. The script counts
requests from power-on, so it keeps its place although `--fields` counts
from takeover. An `end` line must cover the boot too. The save is not
written back. The report's `launch` holds
the digests of both files and the memory choice. No accessory is
supported, and a cartridge with a clock refuses a script that declares
its start.

Compare the complete `report` objects, including the final machine
digest. Each entry in `fields` is one bounded request. A commercial boot
can pass VI fields before takeover, and `--fields` doesn't count those.
The command stops after 600 requests without a takeover. An entry
records the position since takeover, current guest tick and VI event
tick. A null `event_tick` means the request budget expired. The CPU
`share` counts actual retirements, excluding skipped idle laps.
`by_word` is a subset of `compiled`. The separate `thread_cpu_ns`
reading, when available, covers the field loop including RSP preparation
and intermediate checkpoints. It starts with the request in which the
engine takes over. It excludes CPU compilation, the final checkpoint,
close and final digest. Keep it out of the equality check.

Add `--share-by-request` to measure part of a run, for example the
requests in a script after a menu. The top-level `share_by_request`
has one row per `report.fields` entry in the same order, including a
null event tick or a wait with no retirements. Each row has a `request`
number and its own `share`. Numbers start at zero at power-on, as in
the script. Requests entirely before takeover have no rows. The first
row counts only work from takeover onward.

For native coverage, sum `compiled` over the chosen rows and divide by
the sum of `compiled`, `interpreted`, `stepped_inside` and
`stepped_outside` over those rows. Leave the ratio undefined if the
total is zero. Don't add `by_word` again. The whole-run `share` stays
available. Sampling adds host work inside the timed loop.

Replay checks the [recording through EOF](#replay-the-research-cpu-without-devices)
and prints its five counters as JSON. The command requires a named JSON
receipt of at most 4 KiB. Whitespace and member order can vary. It checks
the contract before preparing functions. On success `recording` gives the
complete receipt including the recorded timing and `execution` is
`"untimed"`. The replay CPU consumes logged inputs without advancing
a device clock. Its work counters describe execution across all starts.

The executable tests use an
authored kernel, two fields, real RSP work and a stale plan. These
checks complement the [public trial](#run-the-public-native-trial).

### Save a private CPU fallback record

Use the [cartridge CLI](#run-and-replay-a-cartridge-from-the-research-cli)
with the exact map and plan for this run. Keep the new output and the
separate JSON report under a private directory outside the checkout.
Use new names for both. The file contains guest instructions. Never put
either file in Git or public diagnostics.

```sh
cargo test --locked -p pinch64-program --test native -- fallback:: --ignored --test-threads 1
(
  umask 077
  set -C
  "$bin" cartridge run --fields 2 "$rom" --plan "$plan" --fallback-map "$map" \
    --fallback-record "$private/words.json" > "$private/observed.json"
)
```

For a [derived image](#derive-an-image-from-guest-memory), also supply
`--derived-image "$image"` with the file used for the plan. Keep
`--record` for a separate bus directory if needed. The command stages
the fallback file with mode 0600 and publishes without replacement after
all requests complete. A missing VI event is a budget stop for one request.
An unsupported instruction or a stalled machine fails the run. An error
after publication or a failed output stream can leave files. Use only a
successful run paired with its own complete report.

A game that keeps its code compressed runs words that the cartridge image
lacks. Add `--fallback-memory "$private/memory.bin"` to write all of RDRAM
after the last request to another new private file, by the same rules. The
receipt then has a `memory_sha256`. The file starts with what is in memory
at that moment, with the [limits of any dump](#derive-an-image-from-guest-memory).
Copies of earlier 4 KiB pages can follow, for code at KSEG0 and KSEG1
addresses that RDRAM no longer holds, such as a title screen's. When the
run first retires a word outside the compiled code, it copies the word's
page and both neighbors within 16,384 instructions. Unbroken rows of
copies that hold a lost word go to the file. The run keeps at most 1,024
copies, those of code that stays in RDRAM included, and skips a group that
no longer fits.

**Format.** `pinch64-native-fallback` version 1 is a bounded JSON
observation from [CPU takeover](#count-cpu-fallback-words). The source of
the timing, drawing cost, share and final position is the same live run.
The report adds a separate `fallback` receipt with the SHA-256 of the file
bytes, input identities, number of pairs and `observations_complete`.
The command keeps the words out of the report. Recording affects host
time. Use unobserved runs for performance comparisons.

- `inputs` binds the normalized cartridge, the private machine's source
  schema, the exact map and plan bytes and the optional derived image
  (null for a cartridge map). Each identity is a lowercase SHA-256 digest.
  The plan bytes hashed are the bytes compiled. The map and derived image
  identify the map inputs and never supply executable code. Each map,
  plan and derived image must fit in 64 MiB.
- `interval` records takeover ticks, field request and event counts, the
  last field stop including retirements and faults, and the final state
  digest. `idle_ticks` and `idle_budget` count skipped time separately.
- `words` holds sorted unique rows
  `[pc, word, interpreted, stepped_inside, stepped_outside]`.
  A word can retire on more than one path. `unrepresentable`, `unknown`
  and `dropped` hold triples in the same path order. Each column including
  omissions must sum to its counter in `share`. `call_targets` is empty.
- `--fallback-limit` sets `limit` from 1 to 262,144 pairs, defaulting
  to the maximum. Any omission makes `observations_complete` false.
  The file limit is 32 MiB.

These observations include mapped slow paths. A digest alone cannot show
that a map matches a plan or that a derived image came from this cartridge.
Before selecting additions, the map reader must reproduce the map and
plan with the original inputs, verify the identities and counts against
the trusted run, and check the bytes and relocations. A fallback record
cannot stand in for a whole-route retirement record or establish coverage.

### Learn a cartridge with one command

`learn` does the steps of the sections around this one: an interpreted
start for the first map, a native session that records what fell back and
its memory, a rebuild, and the session again with the new map. Build both
binaries from one checkout first.

```sh
umask 077
cargo build --locked --release -p pinch64-headless --features rdp --bin pinch64
cargo build --locked --release -p pinch64-headless --features hybrid --bin pinch64-hybrid
cargo xtask program learn --interpreter target/release/pinch64 \
  --binary target/release/pinch64-hybrid --work "$private/learned" \
  --fields 3600 --input "$private/play.txt" "$rom" > "$private/learned.json"
```

- Choose a session that reaches play. The start is its first third, or
  `--seed-fields N`. Give `--save` and `--expansion-pak` once: they apply
  to every run. Add `--no-render` for an interpreter without drawing and
  a program that never draws.
- `--rounds` repeats the recorded session and the rebuild up to three
  times. Each round joins a memory file of up to 8 MiB to the image, or
  12 MiB with the Expansion Pak. A cartridge that could exceed 64 MiB
  with them is refused.
- Every native report must equal the interpreted run of the session. Exit
  0 means that all did, 1 that one differed and learning stopped there,
  and 2 that a step failed. `runs` has the [CPU share](#run-and-replay-a-cartridge-from-the-research-cli)
  of each native learning run, and `compiled_percent` is that of the last. It is
  coverage of this session, no measure of speed or of other scenes.
- To measure play after a menu, add e.g. `--share-from-request 1200`.
  Use the zero-based script index from power-on. It must have a field
  stop in the session. Each entry in `runs` gains an `interval` from
  that request through the last, inclusive. It gives both request
  numbers, `retired`, `share` and `compiled_percent` (compiled instructions
  divided by retirements as a percentage, null if none retired).
  The full report comparison and whole-run counts still cover the
  entire session. [Sampling](#run-and-replay-a-cartridge-from-the-research-cli)
  adds host work and larger private reports. Each report must fit in
  64 MiB. Keep the same start on resume.
- To check whether the final plan works on another path, add
  `--holdout-input "$private/other.txt"` from the start. After every
  learning run agrees, the command plays that script twice from power-on,
  interpreted and with the final plan. Both use the same initial save,
  memory size and field count as training. Neither contributes to the map.
  A difference on this script also makes `passed` false and exits 1.
- Read the separate `holdout` for `report_equal`, `share` and
  `compiled_percent`. With `--share-from-request` it also has an `interval`.
  The requested start must exist in both sessions. Use the same scripts on
  resume. The command rejects a byte-for-byte copy of `--input`. Confirm
  that the second script actually reaches different play before drawing
  conclusions about reuse.
- The work directory is private. The result is the `map.N`, `plan.N` and
  `image.N` with the largest N. `NAME.N.err` holds a run's messages.
- After an interruption repeat the command with `--resume`. Finished runs
  are kept, and other inputs, options or binaries are refused. A run can
  outlive a killed command. Until it ends, a resume is refused too.

### Learn while a cartridge runs

`--learn` starts with no map, dump or plan and adds native code to the
running guest. It is a research option of this command and absent from
player builds.

```sh
umask 077
"$bin" cartridge run --fields 5400 --discard-draws --share-by-request \
  --input "$private/play.txt" --learn "$private/learned.plan" "$rom" \
  > "$private/live.json"
```

To carry lessons between sessions automatically, replace
`--learn "$private/learned.plan"` with `--learn-store "$private/plans"`.
Use the same directory on later runs. Keep it private and under your
control. The plans contain guest words. Both options are off by default
and exclude each other, `--plan`, `--record` and fallback recording.

- The runner selects a directory by the normalized cartridge SHA-256,
  research machine source digest, core version, Fast timing name, version
  and costs, drawing percentage, [compiler fingerprint](../../research/pinch64-hybrid/src/compile.rs),
  plan revision and host architecture. Input scripts can differ.
- It checks the key and plan bytes together against the stored SHA-256,
  parses exact words and compiles the plan afresh before starting. Missing,
  mismatched or damaged plans start cold. The checksum detects damage.
  Anyone able to replace both files could also recompute it. Every native
  entry still has to match live guest memory.
- After a successful run, the runner locks the entry again, reads the
  latest plan and adds new regions so concurrent sessions retain each
  other's work. It replaces the plan and checksum separately under the
  lock. An interruption between replacements causes a cold start.
  Plans are limited to 16 MiB. Remove obsolete entries between runs.
- In `learned.store`, `loaded` counts functions prepared before the run and
  `saved` counts functions in the merged plan. Zero means none. A null
  `saved` means the store was unavailable or publication failed. Compare
  the entire `report` with an interpreted run and check `share_by_request`
  for actual native retirements.

Both modes use the same learning rules.

- One request to the guest in eight, each of up to 16,384 instructions, is
  sampled for the words that the interpreter ran. Code that ran in two
  fields or more is taken from RDRAM together with what its branches reach,
  up to a function's return and at most 2,048 words to either side, in up
  to 128 versions for code that changes in memory. Each
  processor but one compiles about 500 words at a time, most used for their
  length first.
- The result goes in between two fields. When that happens depends on the
  host, and the guest must not notice: compare `report` with a run without
  learning, as [above](#run-and-replay-a-cartridge-from-the-research-cli).
- The run keeps to the console's speed, so that compiling takes its share
  of play. In `learned`, `most_behind_ns` says how far a slow host fell
  behind and `waited_ns` how long the guest waited for choosing and
  installing. `lessons` has the request in which each part was chosen and
  installed.
- A compiler or loader that fails ends the learning and not the run.
  `stopped` then has the reason. Every lesson keeps a file descriptor open,
  so the process limit on those also ends it.
- With `--learn`, after a successful run the new private file is a
  [plan](#write-a-native-function-plan) of all that was chosen, also of
  what was not installed in time. Give it to `--plan` in the next session of
  the same cartridge. It is empty if nothing was chosen.
- Code at mapped addresses is taken only as far as the sample saw it.
  KSEG1 uses live RDRAM like KSEG0.
- The command waits for its compilers before it ends, also after an error.
  A signal that kills it can leave them running, and their private temporary
  directories behind.

`share_by_request` shows how soon native code took over. It is coverage, no
measure of speed.

### Rebuild a map from fallback

Keep the original image, retire records, sweep options and the
[private fallback file and trusted run](#save-a-private-cpu-fallback-record).
Use the same checkout that wrote the original map and native plan. Run the
builder with those same inputs, adding the file and its run as a pair.
Here the original build used `--no-sweep`. Use the original image in z64
byte order or repeat `--derived-image` with the original derived bytes.

```sh
(
  umask 077
  set -C
  cargo xtask program map-build --no-sweep \
    --fallback-record "$private/words.json" "$private/observed.json" \
    --holdout "$private/fixed.retire.json" --out "$private/expanded.toml" \
    "$image" "$private/first.retire.json" > "$private/comparison.json"
)
```

The builder checks the bytes against the separate report, including the
runtime source identity. It requires Fast v7 with the recorded costs and
100% drawing. It rebuilds the original map, regenerates the plan and
compares both byte digests. Keep the seed recipe yourself. Different
recipes can produce identical bytes. These checks cannot authenticate
the report or establish how a derived image was made. Use only your own
trusted local files. The new map is published without replacement, with
owner-only permissions on Linux. Keep the inputs and counts private.

To build again from a run of the expanded map, repeat the original command
with a fresh destination and append a second `--fallback-record WORDS RUN`.
Each pair must match the map and plan reached so far, in order, on the
same runtime. A partial file from an interrupted write fails validation.

If a run also wrote its memory, add `--fallback-memory MEMORY`, once per
such run and in the same order. The builder checks each file against its
receipt and joins it to the end of the image for that step and all later
ones. Keep giving the original image. The new map belongs to the longer
image, so make that with `derived-image --out WHOLE ORIGINAL MEMORY...`
before `native-plan`, and pass it to the next run as `--derived-image`.
The whole must fit in 64 MiB. Code that stays in memory repeats in every
file and beside each earlier scene. The builder counts a word again only
where the 256-byte block around it differs, and stops placing code by a
word after 64 occurrences. Two or three files are the intended use.

- `fallback.steps` gives one result per pair. `paths` splits actual C
  retirements and both kinds of reference step. Across all overlays, a
  matching word in a function that the compiler takes counts as
  `mapped_built`.
  A match only in a function the compiler skips is `mapped_unbuilt`.
  The step's `mapped_unbuilt_by_reason` splits those counts by the same
  reasons as `native-build`, using the last matching rejected overlay.
  This tests map membership. It cannot explain a slow path or prove that
  the whole loaded function matched. No address alias stands in for a PC.
- Only unmapped words and variants differing in fixed bits contribute
  placement evidence. The plan's half and jump relocation fields may
  vary. A fully open word cannot prove a different variant. The builder
  still needs bytes and anchors in the image and receives no observed
  call targets from the fallback. `selected_pairs` can therefore exceed
  the number that gain coverage.
- The paths include unresolved membership, unknown fetches, unrepresentable
  addresses and dropped retirements. Any such loss marks the step
  `partial`. With no eligible pairs, a partial step fails and a complete
  one reproduces the old map unchanged. With a memory file it builds again
  on the longer image, which can place words that an original record already
  had. Faults and idle time stay separate.
- Each step's `observed` compares the same known fallback rows before and
  after that step. `original` compares each original record on the first
  and final maps. The optional `--holdout` scores a fixed whole record,
  including its call targets, without using it for placement. Without
  that record `holdout` is null. Compare `gained` and `lost` by retirement
  count. A move from exact to masked loses exact credit even if the total
  inside stays unchanged. The top-level `own_records` includes selected
  observations. Its denominator can grow.
- Whole retire records lack timing provenance. They are placement and
  scoring evidence only. Check actual execution in fresh runs with the
  [new plan](#write-a-native-function-plan) and the original cartridge.
  Compare guest reports and ordered effects under the same profile.
  A map gain alone says nothing about generated execution or speed.

For the public check on Linux x86-64, use a one-field exact recording
to build the seed and a two-field exact recording as a fixed route. On
the same cartridge the Fast v7 research run reaches a new indirect call.
The check isolates its new function, executes it live and in replay, and
changes one word to check stale-code refusal.

```sh
cargo build --locked -p pinch64-headless --bin pinch64
CARGO_PROFILE_TEST_OPT_LEVEL=1 cargo build --locked --profile test -p pinch64-headless --features hybrid --bin pinch64-hybrid
cargo test --locked -p pinch64-program --test native -- rebuild:: --ignored --test-threads 1
```

### Run the public native trial

Use the [same research setup](#run-and-replay-a-cartridge-from-the-research-cli).
From the repository root run the tool tests and the real public workload.

```sh
cargo test --locked -p pinch64-program
export CARGO_PROFILE_TEST_OPT_LEVEL=1
cargo build --locked -p pinch64-headless --bin pinch64
cargo build --locked --profile test -p pinch64-headless --features hybrid --bin pinch64-hybrid
cargo test --locked -p pinch64-program --test native -- --ignored --test-threads 1 --show-output
```

The last command runs the [public controls](../../crates/pinch64-program/tests/native.rs)
for builds, live and replay execution, fallback, map rebuilding and both
trial outcomes. They use sibling `pinch64` and `pinch64-hybrid` binaries
in the same Cargo target directory. Use the optimized test profile for the
20-field console control. A debug build can exceed its process deadline. These controls also need Clang and GNU `readelf`. Add
`trial::` after `--` for just the two trial outcomes.

The [public check](../../crates/pinch64-program/tests/native/trial.rs)
packages the authored guest from the CLI tests as a big-endian MIPS ELF
with the [production IPL3](../../crates/pinch64-core/tests/fixtures/README.md#libdragon-ipl3-production-image).
Its own exception handler returns from four syscalls. The CPU runs a
compute loop alongside an RSP task. Expect two VI fields, generated RSP
work and all nine conditions true. Leaving the compute function out of
the map must preserve the guest reports and fail both coverage checks.
Both trials generate their cartridges, maps, plans and recordings in
temporary storage. CI runs them on Linux x86-64.

To build the map yourself, use the same two binaries on the public
`compute.z64` fixture. Place functions from two fields, then score the
map against three fields. Keep the second record out of `map-build`.
`map-share` measures mapped retirements. The trial measures actual
compiled execution and checks replay.

```sh
(
  set -eu
  umask 077
  work=$(mktemp -d)
  printf 'Trial directory %s\n' "$work"
  cargo xtask roms "$work/roms" > "$work/images.txt"
  rom="$work/roms/compute.z64"
  map="$work/compute.toml"
  target/debug/pinch64 cartridge run --fields 2 --retire-record "$work/seed.json" "$rom"
  cargo xtask program map-build --out "$map" "$rom" "$work/seed.json"
  target/debug/pinch64 cartridge run --fields 3 --retire-record "$work/check.json" "$rom"
  cargo xtask program map-share "$work/check.json" "$map" "$rom"
  cargo xtask program native-trial --binary target/debug/pinch64-hybrid \
    --map "$map" --image "$rom" --work "$work/trial" --fields 2 "$rom"
)
```

Expect all nine conditions to pass. The longer exact run shares its
opening with the seed, so this example does not establish coverage of a
different route. Remove the temporary directory after inspecting the results.

For a separate local trial choose an existing private parent, a symbol
map and the big-endian image that supplies its bytes. The boot cartridge
can differ from the [image used for planning](#derive-an-image-from-guest-memory).
Use a new work directory for each invocation.

```sh
umask 077
cargo xtask program native-trial --binary target/debug/pinch64-hybrid \
  --map "$map" --image "$image" --work "$private/trial" --fields 2 "$rom"
```

Keep the JSON, inputs and work directory private. The tool removes
`PINCH64*` settings from child environments and builds the plan once
with the same Rust map reader. It records the interpreter, runs the same workload with fresh CPU
functions and replays the recording with a fresh build of that plan.
Each live report must declare Fast v7 with full drawing cost, 3 half
ticks per RSP word, 44 ticks for either kind of fill and 1 tick (4
quarter ticks) per burst instruction. The receipt must name this same
contract. Successful replay must report untimed execution and return
the same receipt. Missing or conflicting evidence prevents a verdict.
The tool keeps the receipt and
private diagnostics. Add `--keep-log` to keep the bus stream after replay.

The [trial](../../crates/pinch64-program/src/native.rs) preserves
[the nine conditions](../../docs/audits/2026-12-26-native-runtime-inventory.md#public-trial-acceptance).
Both live commands must succeed, their nonempty final state digests must
match, their entire reports must match and retired and fault counts
must agree with the receipt. Replay must match every checkpoint and
execute more compiled than interpreted instructions. Require one
recorded start, a positive retirement count partitioned across the
four live paths and at least 95% compiled live. The comparison uses
integer counts before any display rounding.

Exit 0 means all nine passed, 1 means at least one failed and 2 means
the trial could not produce a verdict. See `conditions` in the version 2
JSON. A separate interpreter run without logging can supply a thread
CPU time ratio only for matching successful runs with positive samples.
Its failure leaves the verdict intact. A single ratio on this authored
workload cannot qualify performance, adoption or a release.

### Build a code map from retire records

For a prepared run, [rebuild from fallback](#rebuild-a-map-from-fallback)
with the original records and a separate run receipt. The `--holdout`
option compares coverage before and after such a rebuild and requires
`--fallback-record`. To check a single map on an independent record,
use [`map-share`](#measure-the-share-of-a-run-inside-a-code-map).

`map-build` builds the map that `map-share` scores. It reads the
cartridge image and one or more [retire records](#measure-the-share-of-a-run-inside-a-code-map)
of it, writes a new symbol file and prints counts. It reads no
decompilation, symbol table or key. The builder and scorer both check
retirement totals and v2 idle rows. A listed row must have a positive
count. The first comment in the emitted map keeps its historical tool
name so existing fallback receipts still bind the same map bytes.

```sh
cargo xtask program map-build --out "$work/MAP.toml" IMAGE.z64 \
  "$work/first.retire.json" "$work/second.retire.json"
```

`--no-sweep` lists no start that only the sweep below gives. Every start
then comes from a call or from retired code. A sweep's starts are guesses
about code that did not run: on the libdragon control 1 of 72 was absent
from the ELF's functions, and far more are where a compiler leaves dead
code, or where the image is a memory dump with data and stale code
between functions. Without the sweep the same control lists 185 starts,
none absent, finds 185 of the key's 268 functions instead of 256, and
its record's share is the same. The share can be lower without the
sweep: a retired word that no rule placed, and that a swept function
happened to cover, loses the reader's credit. No word that a rule placed
does. Code that first runs on another route is then outside the map
unless a call in mapped code names it.

`--check-sweep` runs the sweep and then lists a swept start only where two
signs of code agree. The first is in the section: calls (`call` and
`call_in_code`) gave at least 20 of its starts, and at least a quarter of
all its starts, swept ones included. The second is at the start: an
`addiu sp, sp, -N` is among the eight words from there, before any `jr ra`,
even where the function is shorter. The check drops swept starts alone. A
`call_in_code` start that only a dropped function's code names stays, so the
map can hold some that `--no-sweep` does not list. Use
it to find functions that no recorded run reached. Each such start is still
`inferred`, and a map that must hold nothing doubtful still needs
`--no-sweep`. The check was measured on five games with a public list of
their functions, on two of them with the rule fixed beforehand. Of the
swept starts that it kept, at most 1.37% in any game were not on the list,
against 6.93% to 77.45% without the check. The limit is 5%. The maps held
25% to 92% of the listed functions with a fixed address, against 17% to 83%
without the sweep
([first three games](https://github.com/boburning/pinch64/issues/2233#issuecomment-8177296591),
[two more](https://github.com/boburning/pinch64/issues/2233#issuecomment-8177930285)).
The two options exclude each other.

It serves gate A1 of the
[native builds proposal](../../docs/audits/2026-12-22-native-builds-proposal.md)
and [#1890](https://github.com/boburning/pinch64/issues/1890). It works
from retire records alone, before the bus log of that issue exists.

- **Place.** A retired instruction is a pair of PC and word. The tool
  looks for the image offset where a run of retired pairs lies. Code that
  a game copied from the cartridge to RAM is found this way, and two
  overlays that ran at one address become two sections. All code placed
  at one offset is one section.
  - A word that the image holds at most 8 times is an anchor. Up to 64
    times is enough where the others lie in aligned 256-byte blocks that
    repeat an earlier block. A run goes on over gaps of up to 0x10000
    bytes with nothing retired, and ends after 8 retired words in a row
    that the image lacks.
  - A placement needs three different anchors among at least eight words
    that the image holds, and the image must hold nine in ten of the
    retired words between the first and the last anchor.
  - A shorter run needs one anchor and at least three words, with no
    retired word beside it that the image lacks. `weak_placements` counts
    these. A section with only such runs is not swept, takes no start
    from a call outside its retired words, and no function in it goes
    more than 64 bytes past them.
  - Words before the first anchor and after the last are any section's,
    so they are left out. A row of them next to an anchor stays, where no
    other word ran at their addresses: a function's first words are such.
  - Where equal runs fit at several offsets, the one that holds more code
    so far wins, then the earliest. This usually keeps a program that a
    joined memory file repeats in one section, with its calls and jump
    tables. A part that fits one copy better can still go there.
  - Afterwards a word that ran alone at its address joins a section whose
    placed words span it when the image holds it there. A relocated word
    joins the section of a placed word within 0x20 bytes.
  - A word that differs from the image only in the field of an
    `R_MIPS_26`, `R_MIPS_HI16` or `R_MIPS_LO16` relocation, on an
    instruction that carries that field, is placed with that relocation.
    An `R_MIPS_LO16` also needs a `lui` of its base register among the
    eight image words before it, so a stack offset or a constant that
    differs is no relocation. `target_vram` is the address that the
    retired words form: for an address half, with the nearest other half
    on the same register within eight instructions, or else the half
    alone, which means nothing to N64Recomp.
- **Start.** Each start has a `basis`:
  - `call`: a recorded call target that was placed. Provenance `observed`.
  - `call_in_code`: the target of a `jal` or linking branch in mapped
    code, when the code there has no reserved word. The target belongs to
    the section whose retired words span it, or else to the caller's
    section when it lies within 0x40000 bytes of them.
  - `retired`: the first word of retired code that no function holds. It
    goes when a function with another basis comes to hold it.
  - `after_function`: found by the sweep below.
- **Extend.** A function is the code that control flow reaches from its
  start, up to the next start or 0x40000 bytes, as one range. `j` and a
  branch that always goes stay inside when the target is inside. A call
  followed by `addiu sp, sp, -N` ends the function, since such a call does
  not return. A path ends at a reserved word that did not retire, and
  after 64 bytes of zero words that did not retire. A word that retired
  is code whatever its encoding.
  - For a function that jumps through a register, three or more words in
    a row, near the section in the image, that are addresses of
    instructions after its start and before the next start that is no
    sweep's are its jump table. The lowest must lie at most 0x2000 bytes
    past the end of the code reached so far: the cases of a switch follow its
    jump, and words that point farther on belong to other code or are
    data. An address whose word is `addiu sp, sp, -N` or a reserved word
    is in no table. A start that a sweep gave at or before the last such
    target is dropped and not swept again.
  - Retired code after such a function, before the next start, joins it.
- **Sweep.** Unmapped code between two functions of a section is cut into
  functions: each starts at the first word that is not zero and must reach
  an end without a reserved word. After a failure the sweep goes on at the
  word after the next `jr ra` and its slot. After the last function it
  stops at the first failure, or after 64 bytes of zero words. Before the
  first, it looks back over at most 0x40000 bytes of valid words and
  keeps only an unbroken row of functions up to it. After the last it
  looks at most 0x40000 bytes ahead. No sweep crosses image offset
  0x1000, where a cartridge's program begins.
  - A block with a jump or branch into the middle of a function of the
    section starts no function, since a function is entered at its first
    word. When that function is the one before the block in its gap,
    with only zero words between them, the block joins it: a compiler
    may put a block of a function after its return. Otherwise the block
    is in no function. Before the first function such a block also ends
    the row: only the functions after it stand.
  - Some compilers leave a second `jr ra` and `nop` after a function's
    own, which nothing reaches. Take the functions of a section that a
    call gave, that do more than return and that end in `jr ra` and
    `nop`. The section shows the habit when there are at least 20 of
    them and at least 1 in 20 is followed by a `jr ra` and `nop` that
    did not run and that no call gave as a start. From then on, a `jr ra` and `nop` right
    after a `jr ra` and `nop` starts no function, and the one after it
    may. When the habit shows only after a sweep, that section's swept
    starts are dropped and it is swept again. Once seen it stays.

`provenance` is `observed` for `call` and `inferred` for the rest. The
tool marks no function `validated`: it has no check for that. Both keys
are extra members of a function's table. N64Recomp's
`Context::from_symbol_file` at the commit named above reads `name`,
`vram` and `size` and ignores other members. A section's `vram` is where
the code ran, not where a relocatable overlay was linked.

The output is one JSON object, `pinch64-map-build` version 2, of counts:
the records and their retirements, pairs `retired`, `anchored` (placed by
the rules above) and `relocated`, sections, and functions by basis with
their bytes and smallest and median size. `own_records` is the share of
the same records inside the map by the reader's rules. It says how much
of what was seen is mapped. It is no measure of another run.
`inside_masked` is the part that retired through a relocation, which
this tool listed itself, and `share_exact` is the share without it, as
the reader prints them. `inside_unplaced` is the part that no rule above placed: a common
word that the image also holds where a function of the map lies. A large
value means the map is credited for code it does not describe. `settled`
is `false` when the build stopped after 200 rounds of sweeping with more
to find. `swept` is `false` with `--no-sweep`, and `sweep_checked` is
`true` with `--check-sweep`.

Known limits:

- **Compressed code is not mapped.** `absent_from_image` counts the
  retired pairs, and their retirements, whose word the image holds
  nowhere and that were not placed. When nothing can be placed the tool
  writes no map. `--derived-image` maps an image that is not the
  cartridge the records name, such as a decompressed one. The output then
  says `"image": "derived, unverified"`. Nothing checks how it was derived.
- **Relocations are only those that retired.** In a section that a loader
  relocated, a `jal` that did not run may hold an unlinked target. The
  tool starts a function from one only when the target lies among that
  section's own retired words. An instruction that first runs on another
  route has no relocation in the map, and the reader then counts it as
  `other_bytes`.
- **A relocation is a claim of the map.** The reader trusts it. A second
  build of the same code that differs only in jump targets and in address
  halves after a `lui` is placed on the first, with relocations.
- **A call target of another overlay starts no function.** Two overlays
  that ran at one address are two sections. A retired call into one
  starts a function there only. The builder whose summary was version 1
  also started one, `call_elsewhere`, in the other, for a reader that
  excluded by address. Where the other section holds the same
  instruction at the target, or one that differs only in a field that a
  relocation could cover, the reader excludes its function there. The
  builder puts no start in the middle of that function to prevent it,
  so its retirements are lost to the share: the summary's `excluded`
  counts them. Version 1's `own_records` excluded by address.
- **A function that only returns, after a second return, is lost** when
  it follows a function that has no second return in a section whose
  compiler leaves them: the sweep then takes the function for the
  second return and the second return for the function.
- **A sweep cannot tell where a section's code ends** when other code
  follows it in the image. Its functions past that end are code of the
  image at addresses where it did not run. They are starts that no key
  has. They take credit when the same words retire there, which common
  words such as `nop` can: `inside_unplaced` counts that.
- **A function with holes is one range.** A start in a hole, such as a
  case that only a two-entry jump table names, becomes an
  `after_function` start.
- **Evidence of the rules.** They were tuned on the pinned libdragon
  fixtures, whose compiler is newer than those of commercial games. The
  rules for a second return, for a block that jumps into a function and
  for functions that never ran came later, from the shapes of the starts
  in maps of commercial games. No key was read for them.

The public controls are in
[`cartridge_run/retire.rs`](../../crates/pinch64-headless/tests/cartridge_run/retire.rs).
One maps the authored overlay guest from its record and expects the
functions that its listing gives. The other maps the pinned
[libdragon crash](../../crates/pinch64-headless/tests/fixtures/libdragon-crash/README.md)
cartridge with its ELF as a derived image, and checks the starts against
the ELF's symbol table. The tool reads the ELF as image words and
interprets none of it. In the key's range of addresses at most 5% of the
reported starts may be absent from the key, as in gate A1, and at least
90% of its functions must be found. Starts outside that range, at the
vectors and the assembly entry code, are not compared.

### Check a code map against a decompilation key

`map-key` compares the function starts in a code map with a list of
functions named by a decompilation of the same game. It reads that key,
the map and the image that the map's `rom` offsets refer to, then
prints counts.

```sh
cargo xtask program map-key MAP.toml IMAGE.z64 KEY.json
```

It serves the second half of gate A1 of the
[native builds proposal](../../docs/audits/2026-12-22-native-builds-proposal.md):
on a keyed game at most 5% of the reported function starts are absent
from the key, and no library function has a wrong name. Recall and
unknown names are reported and not gated. A result relying on any
address-only matches is unscored: no pass or fail is established.

A key is one JSON object:

```json
{"format": "pinch64-map-key", "version": 1, "functions": [
  {"vram": 2147487744, "words": ["27bdffe8", "afbf0014"]},
  {"vram": 2147487744, "words": ["3c028001"], "name": "NAME", "library": true}]}
```

- `vram` is the address where the function runs: an integer, word aligned.
- `words` holds the function's first instruction words as the key's own
  build has them. Each is eight lowercase hexadecimal digits. There are
  at most eight, and there may be none.
- `name` is optional text. `library` is optional and `false` when left
  out. Mark the functions of the system library `true`.
- A `name` that is given is not empty, and no word lies past the last
  address.
- Entries ascend by `vram`, and at one `vram` by their words, compared
  word by word as numbers. An entry whose words begin another's comes
  first. Two entries with one `vram` and the same words are
  refused. So are other members, in an entry or beside `functions`, and a
  key without a function.

Some games load modules at an address that they choose as they run, and
rewrite the fields that depend on it. A key cannot give such a function
a `vram`. Version 2 of the key lists these modules beside `functions`.
A version 1 key is read as before.

```json
{"format": "pinch64-map-key", "version": 2, "functions": [],
 "modules": [{"functions": [
   {"offset": 0, "words": ["27bdffe8", "0c000000", "3c040000"],
    "fields": ["", "R_MIPS_26", "R_MIPS_HI16"]},
   {"offset": 64, "words": ["8c820000"], "fields": ["R_MIPS_LO16"],
    "name": "NAME", "library": true}]}]}
```

- A version 2 key has `functions`, `modules` or both, and at least one
  function in all. `functions` is as in version 1.
- A module is an object with `functions` only. It has no name. The order
  of the modules means nothing.
- `offset` is the function's distance in bytes from the base of its
  module: an integer, word aligned. The functions of a module ascend by
  `offset`, and no two have one offset.
- `words` holds one to eight words, as the module's own build has them.
- `fields` has one entry for each word: `R_MIPS_26`, `R_MIPS_HI16` or
  `R_MIPS_LO16` when the module's own relocation table lists that type
  on the word, and `""` when it lists none. `R_MIPS_32` is refused: it
  rewrites a whole word, which is data.
- `name` and `library` are as in `functions`.

These rules are interpretations of the gate. On December 25, 2026 its
owner accepted that starts are compared by place, that every start
counts and that the figures per kind are reported and not gated, as
[recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8066820295).
On the same day the owner accepted the module rule below, with a repeat
counted once, as
[recorded on #1891](https://github.com/boburning/pinch64/issues/1891#issuecomment-8072375844).
The other rules are this tool's:

- **Place.** A start is compared by its place and not by its address
  alone. A reported start at an address is present in the key when the
  key has a function at that address and the image holds each of that
  function's words at `rom + (address - section vram)` and after. Two
  overlays that run at one address are two key functions with different
  words, and two starts in two sections of the map.
- **Relocations.** A relocation that the map lists at one of those words
  lets the field it rewrites differ. The rule is
  [the reader's](#measure-the-share-of-a-run-inside-a-code-map): the same
  three types on the same instruction kinds, and no credit under
  `R_MIPS_32`. `through_relocation` counts the starts that are present
  only so.
- **Address only.** A key function without words matches every start at
  its address. `by_address_only` counts the starts that only such a
  function matches. They are present in the diagnostic counts, but
  positive `by_address_only` makes the verdict `unscored` regardless of
  the numerical share or library-name counts ([#2036](https://github.com/boburning/pinch64/issues/2036)).
  A wordless entry that finds no start, or a start also matched by a
  worded entry, does not by itself prevent scoring.
- **Every start counts.** Each function of the map is one reported start,
  whatever it came from, and the gated share counts them all, but for
  the repeats of the module rule. `counted` is the reported starts less
  those repeats. It equals `reported` when the key lists no module.
  `absent_share` is the absent starts over the counted ones, as an exact
  fraction and as a percentage rounded down. A scored verdict passes
  when it is at most `--threshold` (default 5), compared exactly, and
  there is no wrong library name.
- **Kinds.** Where the map states a `basis` for its functions, as
  [the builder](#build-a-code-map-from-retire-records) does, `kinds`
  gives the same figures for each basis, `reported` and `counted`
  included, and `unstated` for functions without one. A share is `null`
  where no start is counted. `without_call_elsewhere` gives it without the
  `call_elsewhere` starts. Only maps of the builder's version 1 carry
  them: they served the reader's older rule and are in the middle of
  functions. Both are reported and not gated. Both are `null` when no
  function states a basis.
- **Recall.** A key function is found when some reported start matches
  it. One with words is not found by a start that holds other words at
  its address. `key` gives the count and the share. It is not gated.
- **Names.** Only key functions marked `library` that have a name are
  compared. Each is compared with the name of every start that matches
  it. A name of the form `func_XXXXXXXX_XXXXXXXX`, which the builder
  writes, says nothing. The function is `wrong` when a start has another
  name, `right` when a start has its name and none has another, `unknown`
  when the starts have only builder names, and `not_reported` when no
  start matches. Any `wrong` fails a scored verdict at every threshold.
- **Modules.** Not accepted by the owner. A start that no entry of
  `functions` matches is compared with the modules:
  - The start *fits* a module function when the image holds each of the
    function's words at the start. A word with a field may differ in the
    bits that its relocation rewrites, by
    [the reader's](#measure-the-share-of-a-run-inside-a-code-map) masks
    and on the instruction kinds that carry the field. On another
    instruction the word must be equal. The fields come from the key.
    A relocation of the map excuses nothing here.
  - A fit puts the base of the module at the start's address less the
    function's `offset`.
  - The module is *placed* at that base when the image holds every
    function of the module at its offset from the base, read at the
    image offset of the start's section. The map need not list the
    other functions.
  - A module is placed nowhere unless its functions have together at
    least four different words that are compared whole and are not
    zero. A word that is given again, a `nop` and padding say nothing
    more about the place. Nor is it placed at a base below address 0, or
    where its last word would pass the last address.
  - The start is present when it fits a function of a module that is
    placed so. A start that fits only where no module is placed is
    absent, and `fit_unsupported` counts it.
  - **One function, one count.** A module that ran at two addresses is
    once in the image, and an honest map lists its functions at both.
    The same function at two addresses is one function start. So a
    start is a *repeat* when it fits a module function, where a module
    is placed or not, and a start is already present at its image
    offset, `rom + (address - section vram)`. A repeat is neither
    present nor absent. It is in `reported` and not in `counted`, so it
    changes no share, and `repeated` counts it. The address of a module
    is free, so without this rule a map could list the bytes of one
    placed module at many addresses and thin out its absent starts:
    with it such sections add nothing.
  - Of the starts at one image offset that fit a function of a module
    placed there, the one at the lowest address is present. Two starts
    at one offset and one address are refused, so there is one such
    start. No start is present through a module at an offset where an
    entry of `functions` matches a start. The order of the sections of
    the map and of their functions changes nothing in the output. The
    same bytes fit the same functions, so every other start at an
    offset where one is present through a module is a repeat. At an
    offset where an entry of `functions` matched, a start that fits no
    module function is absent as before.

  A module function is found when a start is present through it. A
  start that an entry of `functions` matches is not compared with the
  modules. A start at the address of an entry whose words the image does
  not hold there is.

  A module function's name is compared as the name of an entry of
  `functions` is, and counts in `library_names`. A start that is present
  through more than one function may have the name of any of them: its
  name is taken for a function when it is that function's name, or when
  it is the name of none of them. So a start that one of two equal
  functions names right makes that one `right` and not the other
  `wrong`. A repeat gives its name to the functions that the start
  present at its image offset is present through, so that every start
  at the offset is compared, as every start that matches an entry of
  `functions` is: one of them under another name makes the function
  `wrong`, whatever the others say. A repeat at an offset where an
  entry of `functions` matched, and an absent start, give their names
  to no function.

The output is one JSON object, `pinch64-map-key-check` version 2:
`verdict`, `threshold_percent`, `reported`, `counted`, `absent`,
`absent_share`, `absent_share_percent`, `by_address_only`,
`through_relocation`, `kinds`,
`without_call_elsewhere`, `key`, `library_names` and `modules`. A start
is absent when it is present neither by `functions` nor in a placed
module. `key` counts the entries of `functions` only, and its `recall`
is `null` when there is none. `--list N` (off by
default) adds `lowest_absent`: the N lowest absent starts as guest
addresses. Exit status is 0 for pass, 1 for fail, 2 for usage or an
input that cannot be checked, and 3 for `unscored` (a complete diagnostic
JSON result with `by_address_only` greater than zero). Unlike a fail,
`unscored` does not establish that the map fails A1.

`modules` is `null` when the key lists no module. Version 1 of the
output did not have it; the module extension did not otherwise change
results for such keys. No figure in it is gated:

| Member | Count |
| --- | --- |
| `modules` | Modules in the key |
| `unplaceable` | Modules with fewer than four different words that are compared whole and are not zero. They are placed nowhere |
| `placements` | Places where a module is placed and a start is present through it: a module, a base and a section's image offset |
| `placed` | Modules with at least one such place |
| `starts` | Starts present through a module |
| `fit_unsupported` | Starts that fit a module function only where no module is placed. They are absent |
| `repeated` | Starts that fit a module function at an image offset where another start is present. They are not counted |
| `ambiguous` | Starts present through more than one function of placed modules |
| `functions`, `found`, `recall`, `recall_percent` | Module functions in the key, those found, and their share |

Known limits:

- **A key is as good as the decompilation it came from.** A function
  that the decompilation lacks is absent here though the game has it. A
  key of another revision of the game matches by chance.
- **The tool makes no key** and verifies none. Whoever holds a
  decompilation writes the key from its symbols and its built image.
- **A short map looks good.** A map that lists few starts, or large
  functions, has few starts to be absent. The gate's wording allows
  that. Only `recall`, which is not gated, shows it.
- **A section without `rom` has no words.** A start there is present
  only through a key function without words.
- **Key words are compared past the function's end**, and past its
  section's, in the image. Only relocations of the start's own section
  apply to them.
- **Few words say little.** A key function without words cannot tell
  overlays apart, and a library function without words is compared with
  the name of every start at its address. Short or common first words
  match other code at the same address.
- **A relocation is a claim of the map.** The check trusts it, as the
  reader does.
- **The words alone say where a module is.** Two modules with the same
  functions cannot be told apart: each start in them is `ambiguous`, and
  each of the two functions counts as found and takes the start's name.
  A copy of a whole module's functions in other code is placed too. The
  floor of four different words is this tool's choice. It keeps a module
  of short stubs or padding from being placed at every such stub.
- **Placements of one module may overlap.** A module whose functions
  repeat is placed at each base where the image holds all of them, also
  where two such bases share bytes. Each start still counts once.
- **The lowest address decides which start is counted** at an image
  offset, and so the basis under which the function is counted. It does
  not decide the names: those of every start at the offset are compared.
  That choice is this tool's.
- **A function without words is present in every section** that the map
  lists at its address, with any `rom`. The rule of one count for each
  image offset covers modules only. `by_address_only` counts these
  starts. Such matches can dilute the apparent absent share, so the
  diagnostic result is not gate evidence and exits 3.
- **A start in a module that the key lacks is absent**, as is a start
  in a module whose image differs from the key's build in one function.
- **A module is read from one section's bytes.** Its functions are read
  at the image offset of the start's section, also past that section's
  end. A module that the map splits over sections with different
  offsets is not placed.
- **A field is a claim of the key.** A field that the module's table
  does not have lets other code fit.
- **A module function that no start reaches is not found**, though the
  image holds it. Only `recall` shows it.
- **A name is compared only from the key's side.** A start that carries a
  library function's name at a place where the key has another function
  is not counted.
- **Sizes are not compared.** The check is of starts.
- Two functions of the map at one place, a section's image offset and an
  address, are refused: one start would count twice. A `basis` that the
  builder does not write is refused.
- The image is read big-endian (z64). A byte-swapped or little-endian
  cartridge image is refused. Nothing binds the image to the map or to
  the key.

Keys are private and stay out of Git, as do the map, the image and the
output of a private game. The output holds counts and no name. Messages
never repeat a path, a section name or a function name. `lowest_absent`
names guest addresses. Report only authorized counts.

The [public control](../../crates/pinch64-program/tests/key.rs) uses authored images with
hand-counted expectations. One case checks a map that the builder made.

### Explore a cartridge from snapshots

`explore` makes the retire records that `map-build` reads, without a
route. It serves [#1894](https://github.com/boburning/pinch64/issues/1894):
try inputs from snapshots, keep the inputs that reach unseen code and
repeat from there.

```sh
cargo xtask program explore script --out "$work/start.script" --fields 3000 \
  2400:1:1:1000 2480:33:10:8000
cargo xtask program explore run --binary target/release/pinch64 --work "$work/x" \
  --seed 1 --rounds 60 --fields 600 --keep 50 \
  --start-fields 3000 --start-script "$work/start.script" IMAGE.z64
# If interrupted, repeat the same run with --resume and the same work directory.
cargo xtask program map-build --out "$work/MAP.toml" IMAGE.z64 "$work"/x/nodes/*/retire.json
cargo xtask program explore image --binary target/release/pinch64 --work "$work/x" \
  --out "$work/DERIVED.z64" IMAGE.z64
```

- **`run`** plays a start segment of `--start-fields` fields from boot,
  with `--start-script` as its input or with the controller at rest. Then,
  `--rounds` times, it tries `--tries` segments of `--fields` fields. Each
  starts at the snapshot that a kept segment left before its last field,
  and records what retires from there. A segment is kept when its record
  holds at least `--keep` pairs of PC and word that no kept record held.
  `--last N` starts only from the N latest snapshots.
- **Deep starts (`run --start-state STATE`)** use a trusted headless
  `cartridge run --state-out REQUEST=FILE` checkpoint from the same build,
  cartridge and launch profile instead of running the initial segment from
  boot ([#2233](https://github.com/boburning/pinch64/issues/2233)). Use the
  same `--expansion-pak` setting and default render scale 1 (or `--no-render`
  for a state written without a renderer). The explorer checks the state
  envelope, covered SHA-256, absolute request and render choice; the engine
  itself checks actual snapshot compatibility and restoration. Always load
  only states produced by your trusted build. If it stands before request
  R, `--start-fields N` executes N requests from R through R+N-1, captures
  the first kept snapshot before R+N-1 and retires only from R. All script
  fields are **absolute**: start-script lines must be within R..R+N-1;
  without a script the controller is neutral. For example, for a state
  before request 180, `--start-fields 60 --start-script SCRIPT` allows
  script fields 180 through 239. Subsequent segments retain the script
  from R, with absolute fields and boundaries. The deep-start manifest
  is version 2 with `start_state` containing the whole checkpoint's SHA-256,
  absolute `request` and `render_scale` (1 or null); boot manifests remain
  version 1. Each version 2 kept node also records the exact whole saved
  state SHA-256. The explorer checks each produced snapshot's envelope,
  covered digest, render choice and expected request before committing an
  attempt (even a rejected one), and checks kept snapshots again on resume.
  `fields_run` counts only the start and trial requests actually
  performed after R (including each overlapping boundary request); pairs
  come only from those retire records, not from acquiring the checkpoint.
  The local resume recipe also binds the exact checkpoint bytes. Repeat
  `--start-state` on resume and keep that file unchanged, outside the
  disposable exploration directory. Keep the original checkpoint and its
  acquisition recipe private; for comparisons, record
  acquisition effort/time, build, launch profile and route depth separately
  from exploration wall time, preparation coverage and validation coverage.
  A checksum identifies the checkpoint; it is not proof of guest progress.
- **The generator knows no game.** A segment has one of four styles,
  drawn from the seed: `mash` (twice as likely as `walk` or `idle`) is
  short presses of START, A, both or B with pauses; `play` (three times
  as likely) holds a random set of buttons and one of nine stick
  positions for 4 to 90 fields; `walk` is `play` without START, the pad
  and L; `idle` holds nothing. A snapshot is drawn more often when it
  found more, was tried less and came later.
- **`script`** writes menu input from the caller's recipe.
  `FIRST:EVERY:COUNT:BUTTONS` schedules `COUNT` presses of the hexadecimal
  mask `BUTTONS`, `EVERY` fields apart from field `FIRST`. Each press
  lasts `--hold` fields (default 3). Reserve a separate release field
  before the next press and within `--fields`. For instance,
  `--fields 4 --hold 1 0:2:2:1000` presses Start on fields 0 and 2
  and releases it on fields 1 and 3.
- **`image`** runs one field past each kept snapshot with
  `--memory-out`, picks the dump that holds the most retired pairs at
  their RDRAM addresses, then the one that adds most, until a dump adds
  fewer than `--min-gain` pairs (default 40) or `--max-dumps` (default
  10) are picked, and joins them to the cartridge in the order of their
  segments, as [`derived-image`](#derive-an-image-from-guest-memory)
  does. `--expansion-pak` dumps 8 MiB.
- **Everything follows from the image, the build, the options, the seed
  and the initial state (if supplied).** Unless explicitly resuming, the work directory must be new.
  `run` prints its manifest and writes it to `manifest.json`: the options,
  and for each kept segment
  its parent, style, fields, new pairs and the SHA-256 of its whole input
  script and of its retire record. `image` prints the layout of
  `derived-image` with each part's segment and field count. A second
  party who runs the same commands compares those digests. The manifest
  now records `generator: mt19937-v1`. The Rust generator preserves the
  original integer-seed draws, rejection sampling and round-wide parent
  selection. `image` also reads completed boot and deep manifests made
  with the older generator.
- **`run --resume`** continues only the identical recipe in the existing
  work directory. Repeat all arguments, adding `--resume`. The local
  `recipe.json` binds the cartridge bytes, headless executable, launch and
  search options, original start script bytes (if supplied) and exact
  `pinch64-program` executable. It also binds a supplied checkpoint.
  A change to either executable invalidates journal resume.
  After changing the explorer, resume interrupted older runs using their
  original checkout and executable files. In particular, resume a Python
  journal with that checkout and interpreter. The Rust explorer reads
  completed older manifests for `image` but cannot resume those journals.
  The local journal is not part of the scorer manifest. Keep the whole
  directory private and unchanged, and use the same host runtime, libraries and
  environment. The recipe does not establish that these are equivalent.
  Identity is checked when invoking the tool, not continuously: keep the
  cartridge, start state, start script and executable unchanged during the
  run. Do not rebuild or replace the executable at the same path while it is running.
  Both `run` and `image` resolve a bare executable name using the host's
  PATH search; use an explicit path, including `./pinch64` for a local
  executable, to select it instead.
  Each attempt commits by renaming its complete directory on the same local
  filesystem. Its `receipt.json` records the input and decision, and hashes
  the kept snapshot and retire record. A rejected attempt retains only its
  input and receipt, including the gain below the keep threshold. A small
  progress watermark detects missing committed attempts and may lag the
  last atomic rename by one if interrupted. Resume replays the original
  seeded draws and parent visits, validates the receipts, kept artifacts and
  coverage, and runs only the first uncommitted attempt and those after it.
  It discards leftover `.pending-*` directories, not committed artifacts.
  It refuses mismatched recipes or inconsistent evidence. If already
  complete, it verifies and prints the same manifest without running the
  guest. Old work directories without a recipe and receipts cannot resume;
  their completed manifests remain usable by `image` and the scorer.
- A kept segment's files are `nodes/NNNN/input.script` (the whole input
  from boot or the initial deep state), `retire.json`, `state`, `receipt.json`
  and, after `image`,
  `memory-400000.bin` (`memory-800000.bin` with `--expansion-pak`). A
  record from a snapshot equals the one a run from boot (or the original
  deep state, using `--state STATE`) writes with the same script, absolute
  `--fields` (`node.end + 1`) and `--retire-from` (`node.start`), and so does
  the memory. For deep runs `image` also checks every kept snapshot's
  exact SHA-256, expected request and render choice before dumping; its layout
  includes the original `start_state` identity and parts' `fields` remain
  absolute request counts. `image` uses kept snapshots; it does not need
  the original checkpoint until the scorer independently replays a recipe.
  `image` refuses a work directory whose launch options, scripts or
  retire records are not the manifest's, and makes every dump again
  from its snapshot, whatever an earlier call left. It cannot check a
  snapshot's semantic contents: the scorer's own run from boot or the
  exact original deep state is the independent check of a dump.
- **A change to the draws changes every recipe.** [Generator tests](../../crates/pinch64-program/src/explore/draws.rs) pin
  the generator's output for three seeds. An edit that fails it needs a
  new `version`.

Limits:

- **It finds what random input finds.** Code behind a puzzle, a long
  walk or a menu that the start script does not pass stays unseen. The
  manifest says how many pairs each segment added, which shows when a
  run has stopped finding code.
- **Runs are in sequence.** `--tries` adds segments to a round, not
  processes. Run one process for each game and one writer per work directory.
  A lock excludes concurrent `run`, `run --resume` and `image` writers. On
  POSIX a worker that outlives the explorer retains this lock until it exits.
  On Windows ensure the previous `pinch64` child has stopped before resuming.
  Recovery covers process interruption on a local filesystem, not sudden
  power loss, deliberate modification or deletion of the whole journal.
- **Shown on one kind of host.** Equal digests on a second host with
  another renderer are not shown; a dump of a rendered run includes what
  the renderer wrote back.
- **The manifest names no build.** The local resume recipe checks the
  executable bytes, not its commit or build features; the reproducible
  scorer recipe must still state those. Environment variables that change
  how `pinch64` runs reach it unchanged. A snapshot hash checks file
  identity, not the semantic correctness of restored guest state.
- **One failed run stops the current invocation** with no completed
  manifest. Resume after fixing the interruption without changing the
  recipe. If interrupted before the initial local recipe is published,
  start a new directory; no guest attempt has been committed. Past 9,999
  kept segments the directory names no longer sort in order.
- Retired code outside KSEG0 and KSEG1 of RDRAM is not counted by `image`.
- Output and work files of a private game are private.

The public controls are in
[`cartridge_run/retire.rs`](../../crates/pinch64-headless/tests/cartridge_run/retire.rs).
`the_explorer_replays_from_its_seed_and_from_boot` uses the authored
overlay guest: two runs with one seed agree to the byte, and the derived
image's part has the digest that `cartridge run --memory` reports from
boot. `kept_segments_from_snapshots_replay_from_boot` uses the pinned
libdragon crash cartridge, whose inspector reads the controller: every
kept segment, two snapshots deep, is played again from boot by a plain
run, and its retire record and memory are the explorer's byte for byte.

### Derive an image from guest memory

A code map gives each function an offset in an image. A game that holds
its code compressed, or relocates it when it loads it, runs words that the
cartridge image lacks. Guest memory holds them once the game has loaded
them. `cartridge run --memory-out` writes a range of guest memory after a
run's last request ([TESTING.md](../../docs/TESTING.md#memory-ranges-and-dumps)), and
`derived-image` joins such dumps to the cartridge image.

```sh
target/release/pinch64 cartridge run --render --fields 3000 --input "$work/a.script" \
  --memory 0:0x400000 --memory-out "$work/ram-a.bin" IMAGE.z64
cargo xtask program derived-image --out "$work/DERIVED.z64" IMAGE.z64 "$work/ram-a.bin"
```

The derived image is the cartridge image's bytes as given, then each dump
in the order given, with no padding. For a dump of RDRAM from address 0,
the word at KSEG0 address `A` is at `offset + A - 0x80000000`. Use
`0:0x800000` with `--expansion-pak`.

The output is one JSON object, `pinch64-derived-image` version 1: the
offset, byte count and SHA-256 of the cartridge and of each part, and the
byte count and SHA-256 of the whole. It names no path.

- **The recipe is the evidence.** The same build, image, launch options,
  input and request count give the same dump. A second party rebuilds the
  image from those and compares the digests. This tool checks nothing:
  [`map-share`](#measure-the-share-of-a-run-inside-a-code-map) still
  marks such an image `derived, unverified`.
- **A dump holds what was loaded at its moment.** Code that a later scene
  loads is in another dump or in none. Several dumps of one game overlap
  where code stays in place.
- **Dirty data-cache lines are not in a dump**, as with `--memory`. Code
  that a game has just stored and not yet written back is missing, and
  an instruction-cache line may still hold words that RDRAM has lost.
- The whole may not exceed 64 MiB, the readers' limit.

A dump and a derived image of a private game are private.

### Carry a cheat file to another version

A cheat file names addresses of one version of a game. Another region or
revision keeps the same variables elsewhere, so the player refuses a file
made for a version that its `cartridge` lines do not name. `carry` writes the
file for the other version from the main memory of both:

```sh
for version in FIRST SECOND; do
  target/release/pinch64 cartridge run --fields 2100 --input "$work/start.script" \
    --memory 0:0x400000 --memory-out "$work/$version.bin" "$version.z64"
done
cargo xtask program carry --out "$work/second.cht" \
  "$work/FIRST.bin" "$work/SECOND.bin" first.cht
```

It aligns the code that both versions hold and reads which address each
aligned pair of instructions forms. Such a pair says where one variable went.
It needs no symbols and nothing about the game. An address is carried by one
of these, or left out with the reason:

| Evidence | The address |
| --- | --- |
| `code` | is in or next to code that both versions hold |
| `reference` | is formed by code that both versions hold |
| `neighbors` | lies between two known variables, at most 16 KiB apart, that moved by the same distance |
| `contents` | is surrounded by equal contents, which moved like a nearest known variable |

- **A cheat is carried whole or left out.** All places that a repeater
  stores to must move together. Values stay as they are, so a cheat is also
  left out if it stores or compares an address of the first version: a
  pointer, a jump, or either half of an instruction pair that forms one.
- **Repeated code is left out** where the versions show a different number of
  repeats, since nothing says which repeat is which. The tool can't see that a
  version has as many repeats in another order. Where several changes are
  close together, or little code around the repeats matches, a repeat can
  still be taken for its neighbor.
- **The output has the form of the input**, one code per line with `[NAME]`
  lines, or a RetroArch `.cht` file with its cheats numbered again. Comments
  are not kept. `cartridge` lines name the first version, so the output has
  none. Add the line for the second version by hand.
- **Take both memory files at about the same point** of the game, in play if
  possible. Code that only one of them holds can't be aligned. Objects that
  the game places while it runs have no fixed address, and their cheats are
  mostly left out.
- **Carried is not tested.** The report says how each address was found, not
  that the cheat works. Try it, as with any cheat file.

The report is one JSON object, `pinch64-carry` version 1, with the evidence or
the reason for every cheat. It names no path, but it holds the cheats' names.
The files of a private game are private. The
[authored control](../../crates/pinch64-program/src/carry/tests.rs) builds two
versions of a small program and checks each kind of evidence and each reason.

### Carry a code map to another version

`carry-map` does for functions what `carry` does for cheats. It takes the
same two memory files and a code map of the first version, and writes the map
of the second: the name, start and size of each function. The map can come from
[the builder](#build-a-code-map-from-retire-records) or from a symbol list in
the same form.

```sh
cargo xtask program carry-map --out "$work/second.toml" \
  "$work/FIRST.bin" "$work/SECOND.bin" first.toml
```

A function's start comes from one or more of these. If they disagree, the
function is left out:

| `start_by` | What says where it starts |
| --- | --- |
| `aligned` | its first word, in code that both versions hold. Without other evidence, a return must come right before it in the second version |
| `called` | the calls to it in code that both versions hold |
| `pointed` | instruction pairs there that form its address |
| `between` | the known functions on both sides, when everything between them is the same but for addresses |

- **`alike` functions** have the same words but for the addresses in them, and
  those don't contradict what is known of the variables and functions there.
  Another constant or structure offset makes a function changed.
- **A changed function** ends at the first return or endless jump that no branch
  before it passes, if that rule also gives the right end in the first version.
  Otherwise, as with a switch table, its last word must be found, and the next
  function must follow it. More than half of its words must be the same in both
  versions.
- **Left out** is also a function that only the first version calls, unless
  `between` finds it, and one that shares its place with another. So list one
  overlay for an address, the one that is loaded.
- **Copies can be confused.** Equal functions, and those that differ only in a
  variable or callee that nothing else tells apart, can change names if they
  change places, or if one is removed and another stays. A changed function can
  also be a sibling that is more than half the same. So `alike` doesn't prove a
  name, and a function that isn't `alike` needs a check first.
- **A changed offset or constant can cost a function.** If only alignment shows
  where it starts, a function in which only such values changed is left out,
  because another function may be there. A call or a pointer to it prevents
  that.
- **Only KSEG0.** A function at an address that the game maps through the TLB
  is outside the memory file.
- **The same compiler settings are needed.** Two versions that were compiled
  with different ones have little code in common, and almost everything is left
  out.
- **The output has one section**, without `rom` offsets, relocations or a
  `basis`. So `native-plan` and `map-key` can't check it against an image.

The report is one JSON object, `pinch64-carry-map` version 1, with the evidence
or the reason for every function. It holds the names and addresses of the map.
Names from a symbol list keep that list's terms. The
[authored control](../../crates/pinch64-program/src/carry/functions/tests.rs)
lays out two versions of a small program and compares with the second layout.

### RSP product check

`rsp-products` sums four 16.16 products in each of eight lanes. The
multipliers are −1.25, 0.5, 3.5 and 1.75. The inputs are exact eighths,
so the four products sum to 4.5 times the input without rounding. After
4,096 iterations the RSP stores the signed, saturated integer parts
`6, −11, 14, −21, 1155, −578, 32767, −32768` and the eight raw low
slices. For example, −2.25 × 4.5 is −10.125, which splits into −11 and
`0xe000`. The CPU copies both vectors to RDRAM and restarts the task.
`rsp-vector-entry` moves the independent counter decrement from the
start of the loop to just before BNE. Both versions execute the same
multiply-adds, but the branch now targets VMUDL.

```sh
for image in rsp-products rsp-vector-entry; do
  for rsp in 0 1; do
    PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
      --format json --rsp-block-stats \
      --until-memory 0x300000:0006fff5000effeb0483fdbe7fff8000c000e0001000c0006000e0000000e000 \
      "$image.z64"
  done
done
```

Use a headless build with `native-rsp`. For each image,
require the marker and matching guest reports with blocks off and on.
Check RSP execution in `rsp_blocks`.
An immediate successor can enter a vector block even when the first
word is VMUDL. A new local window or a failed block attempt leaves
vector starts on the ordinary path, including vector batching.
On x86-64 and little-endian AArch64 check for a positive `promotions` count
and more than 800,000 `product_words` in each enabled run. Compare
`issued.generated` with the handler build to count the change in committed
work. For paired timing, omit the marker and observer, use the same 18
fields in both builds and compare equal guest work with RSP blocks enabled.

### RSP sum check

`rsp-sums` supplies VCO = `ffad` to each operation. Only lanes 0, 2, 3,
5 and 7 receive a carry or borrow. Lane 0 adds 32767 + 0 + 1, giving
`7fff` in the destination but `8000` in the low accumulator. Lane 3
subtracts −32768 and a borrow from 32767, giving `7fff` and `fffe`.
The CPU copies both VCO readbacks, then the eight lanes of each result
in order of addition, its low slice, subtraction and its low slice.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats --memory 0x300000:8 \
    --until-memory 0x300008:7fff80018000000080007fff8000555680008001800000007fff80007fff55567ffe800080007fff800180007fffcf127ffe7fff8000fffe800180007fffcf12 \
    rsp-sums.z64
done
```

Use a headless build with `native-rsp`. Require the marker, matching
guest reports and the SHA-256 of eight zero bytes for the two cleared
flags (`af5570f5a1810b7af78caf4bc70a660f0df51e42baf91d4de5b2328de0e83dfc`).
On x86-64 and little-endian AArch64 require positive `sum_words` when
enabled. The surrounding CTC2 writes and CFC2 reads exercise reloads
and forwarding. Use `rsp-flag` to time consecutive VADD instructions
without those moves.

### RSP selection check

`rsp-select` uses the eight input pairs from the
[comparison and merge case](../../crates/pinch64-core/tests/rsp_reference.rs).
Lanes 0–3 tie with neither, low, high and both VCO bits set.
Lanes 4–7 compare −32768 with 32767, the reverse pair, −1 with 0
and 0 with −1. Read four VCC words at `0x300000`.

| Instruction | Word | Lanes selecting VS |
| --- | --- | --- |
| VLT followed by VMRG | `00000058` | 3, 4, 6 |
| VEQ | `00000003` | 0, 1 |
| VNE after VEQ cleared VCO | `000000f0` | 4–7 |
| VGE in the branch slot | `000000a7` | 0, 1, 2, 5, 7 |

Five vectors follow in order. Check the signed minimum, the VMRG result
(VS in lanes 3, 4 and 6 and zero elsewhere), VT, VS and the signed
maximum. The final word at offset 96 is the CPU sum of 1 through 4,096,
`00800800`.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:0000005800000003000000f0000000a7 \
    --memory 0x300000:100 rsp-select.z64
done
```

Require the marker and matching guest reports. The SHA-256 of those 100
bytes is `35d77e4961c5e685af99aef3dbe5bf1fb2de5eecb2ce7910816d7298443bef02`.
With blocks on, require positive `select_words` on x86-64 and little-endian
AArch64. Other hosts still run the selection handlers. To check
continuation, replace the marker with `--roundtrip-after 1` and compare
with an uninterrupted run.

### RSP clipping check

`rsp-clip` uses the mixed-sign inputs from the
[RSP reference restore case](../../crates/pinch64-core/tests/rsp_reference.rs).
The [pinned clip cases](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_vector_arithmetic.rs#L1548-L1712)
and [control reads](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/rsp/op_cfc2_ctc2.rs)
give the following checks. VCH marks lanes 0, 2 and 3 in VCE because
their opposite-sign sum is −1. VCL consumes those flags after three
CFC2 reads. VCR in the branch slot uses one's complement.

At `0x300000` expect four vectors followed by eight words in guest byte order.

| Offset | Source | Value |
| ---: | --- | --- |
| 0 | VCH | `00010001 80008001 ffff4000 8000fffe` |
| 16 | VCL | `ffff0001 ffffffff 0000ffff ffff0001` |
| 32 | VCR | `00000001 7fff8000 ffff4000 8000fffe` |
| 48 | VSAR of ACC_LO | Same as VCR |
| 64 | VCO, VCC and VCE after VCH | `0000701f ffff87cf 0000000d` |
| 76 | VCC, VCE and VCO after VCL | `000007c5 00000000 00000000` |
| 88 | VCC after VCR | `ffff87cd` |
| 92 | CPU sum of 1 through 4,096 | `00800800` |

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:0001000180008001ffff40008000fffe \
    --memory 0x300000:96 rsp-clip.z64
done
```

Require the marker, matching guest observations and SHA-256
`470cfcb262e8a55b6698fb9c27fdb6f02ddccd97d4d0de963995c7ab06a15c41`
for the 96 bytes. With blocks enabled, the hot loop has six CFC2 reads
per three clips. On x86-64 and little-endian AArch64 require positive
`select_words` and twice that many `move_words`. For continuation replace the marker with `--roundtrip-after 1`.

### RSP logic and move check

`rsp-logic` repeats a vector loop 4,096 times. The CPU copies ten
vectors in order to `0x300000`. Check them against the inputs in
[`rsp_logic`](../../crates/pinch64-fixtures/src/rsp.rs) and the [vector logic and move cases](../../crates/pinch64-core/tests/rsp_reference.rs).

| Vector | Expected lanes |
| --- | --- |
| v3, v4 | VSAR reads the high and low halfwords of each signed 16 × 16 product from ACC_HI and ACC_MD after VMUDH. |
| v5–v9 | AND, NAND, OR, NOR and XOR of each lane of v1 with `0405`. Lane 6 starts at `cc33` and yields `0401 fbfe cc37 33c8 c836` respectively. |
| v10, v11 | Inverted XOR. VSAR saves the original in v11. VMOV changes only lane 5 of v10 from `3736` to `0405`. |
| v12 | VSAR in the branch slot sees all of ACC_LO after VMOV, `0001 0001 0203 0203 0405 0405 0607 0607`. |

The last word at offset 160 is the CPU sum of 1 through 4,096, `00800800`.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:ffffffffffdf00030156fefefec7007f \
    --memory 0x300000:164 rsp-logic.z64
done
```

Require the marker, matching guest reports and the SHA-256 of the 164
bytes, `c002c1a0654bf1f574f4c42d108c5d5f8ef2b39a074f07520402f8d948b997f2`.
On x86-64 and little-endian AArch64 require positive `logic_words` and
`move_words` with blocks enabled. Other hosts continue through their
core handlers. Replace the marker with
`--roundtrip-after 1` to check continuation.

### RSP fractional product check

`rsp-fractional` uses the eight input pairs from
[`vector_products_restore_all_accumulator_slices`](../../crates/pinch64-core/tests/rsp_reference.rs).
In each of 4,096 iterations VMULF sets the accumulator to `2ab + 32768`
for signed halfwords `a` and `b`. VMACF in the branch slot adds `2ab`
without rounding again. Each destination takes the signed, saturated
integer part after division by 65,536 rounded down. For example,
−32768 × −32768 gives `7fff` both times, but the accumulator changes
from `0000:8000:8000` to `0001:0000:8000`.

The CPU copies the two destinations and the high, middle and low slices
to RDRAM. Use a headless build with `native-rsp`.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats --memory 0x300000:16 \
    --until-memory 0x300010:7fff80000001ffffffff7fff000140000001ffff0000ffffffff000000000000000000020001fffffffffffc0001400080008000800080007ffc800400008000 \
    rsp-fractional.z64
done
```

Require the marker, equal guest observations and the SHA-256 of VMULF's
`7fff800100010000ffff7ffe00002000`
(`0341eaaa49bad9f3ab712b1ec58b42a4f44f378efe0c3071e6714e719af6941a`).
These are the loop's only products. On x86-64 and little-endian AArch64
require positive `promotions` and `product_words` with blocks enabled.

### RSP transfer check

`rsp-transfers` increments a word at DMEM 0 to 4096. The last two
doubleword loads start at 4092 and 0, so the vector holds
`11223344 00001000 00001000 55667788` in guest byte order. The next
load starts at element 13 and fits only the first three bytes of the
count. Two more loads put `10 00` at elements 1 and 2 and `55` at
element 9. The result is `11100044 00001000 00551000 55000010`.

The stores copy eight bytes from element 12, four from 4, two from 15
and one each from 6 and 9. The first and third wrap to element 0.
The last store is in the branch delay slot. While the RSP runs, the CPU
sums 1 through 4096 and writes the result (4096 × 4097 / 2 = `00800800`)
to 0x300010. After BREAK the CPU copies the 16 bytes to RDRAM at
0x300000 before restarting the task.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:5500001011100044000010001011105500800800 \
    rsp-transfers.z64
done
```

Build headless with `native-rsp`. Check the marker, equal guest reports
and equal total issues with blocks off and on. In the enabled run require
positive `promotions` and `transfer_words` and zero `product_words`.
For a comparison with an older handler build, enable blocks in both
and check the increase in `issued.generated` against the decrease in
`issued.helpers`.

### RSP quad transfer check

`rsp-quad` increments a word at DMEM 4080 to 4096. On the last trip LQV
loads the final row (`00001000 11223344 55667788 99aabbcc`). A load from
address 5 at element 14 fits only `d1 d2` in the vector. The next load
starts at 4096 − 3 and copies `aa bb cc` to elements 4 through 6 before
the row ends. An aligned SQV writes the result at address 16.

The SQV in the delay slot starts at address 37 and wraps from element 15
to 0. It preserves `80 81 82 83 84` and writes the next eleven bytes
(`aa d1 d2 00 00 10 00 aa bb cc 44`). The CPU copies the two rows to
0x300000 after BREAK. The word at 0x300020 is the sum of 1 through 4096.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:00001000aabbcc445566778899aad1d28081828384aad1d200001000aabbcc4400800800 \
    rsp-quad.z64
done
```

Use the [transfer check](#rsp-transfer-check) comparisons. With native
RSP blocks enabled, expect generated quad transfers on x86-64 with SSSE3
and little-endian AArch64. Other hosts can run these through handlers.

### RSP vector byte check

`rsp-bytes` combines the [LRV and scalar move cases](../../crates/pinch64-core/tests/rsp_reference.rs).
Both vectors start with bytes `a0` through `af`. LRV reads from DMEM 16
through a varying endpoint. The last trip replaces the tail of v1 with
bytes `10` through `17`. A read across the join at byte 7 feeds a write
to v2 at byte 3. Two more writes to v2 put `7e12` at the start and only
the high byte of `81a5` at the end. The read at byte 15 wraps to byte 0.

| Offset from `0x300000` | Expected bytes | Origin |
| --- | --- | --- |
| 0 | `a0a1 a2a3 a4a5 a6a7 1011 1213 1415 1617` | v1 |
| 16 | `7e12 a2a7 10a5 a6a7 a8a9 aaab acad ae81` | v2 |
| 32 | `ffffa710 ffff817e 00007e12 00001617` | MFC2 at v1[7], v2[15], v2[0] and v1[14] in the slot |
| 48 | `00800800` | CPU sum of 1 through 4,096 |

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:a0a1a2a3a4a5a6a71011121314151617 \
    --memory 0x300000:52 rsp-bytes.z64
done
```

Require the marker, matching guest observations and the SHA-256 of the
52 bytes, `097fd550fb49540ef69471ed774bce4a9f860396a2fca497939e041313a06a88`.
With blocks on, the hot loop has seven scalar moves per LRV. On x86-64
with SSSE3 or little-endian AArch64, check positive `transfer_words`
and seven times as many `move_words`. Without SSSE3 on x86-64 only
the moves can run directly in that loop. For continuation replace the
marker with `--roundtrip-after 1`.

### RSP packed load check

`rsp-packed` visits all 4,096 DMEM addresses. On the last trip, LPV
into v1 and the LUV in the delay slot repeat the
[packed transfer cases](../../crates/pinch64-core/tests/rsp_reference.rs).
The CPU copies v1 through v5 to `0x300000` after BREAK.

| Vector | Final input | Lane result |
| --- | --- | --- |
| v1 | Element 6 at address 35 wraps from 47 to 32 | `e000 f000 ff00 1000 2000 3000 4000 5000` |
| v2 | Element 1 at address 4091 reads six bytes then two from address zero | `3b80 4400 4c80 5500 5d80 6600 0880 1100` |
| v3 | LPV starting at 4093 | `aa00 bb00 cc00 1100 2200 3300 4400 5500` |
| v4 | LUV starting at 32 | `0800 1000 1800 2000 2800 3000 3800 4000` |
| v5 | v3 XOR v4 | `a200 ab00 d400 3100 0a00 0300 7c00 1500` |

At offset 80 the CPU writes the sum of 1 through 4,096, `00800800`.

```sh
for rsp in 0 1; do
  PINCH64_NATIVE_RSP=$rsp pinch64 cartridge run --fields 4 \
    --format json --rsp-block-stats \
    --until-memory 0x300000:e000f000ff0010002000300040005000 \
    --memory 0x300000:84 rsp-packed.z64
done
```

Require the marker, matching guest observations and the SHA-256 of the
84 bytes, `5df52ac0b3a95cc5391944d71fb13d54864181b5b3fb86b3dd99a484e768a002`.
With blocks enabled on x86-64 with SSSE3 or little-endian AArch64,
expect positive `transfer_words`. Only the packed loads are in the hot
loop. Replace the marker with `--roundtrip-after 1` to check continuation.

### Compare RSP execution

Stage a headless build with `--features native-rsp`. Repeat `--rsp-blocks`
once per build, in order. The benchmark sets `PINCH64_NATIVE_RSP` in each
child process, requests `--rsp-block-stats` and verifies the reported switch.
The same executable can occupy both positions.

```sh
cargo xtask bench run --fields 18 --runs 4 --timeout 30 --format json --baseline 1 \
  --rsp-blocks off --rsp-blocks on "$comparison/rsp-flag.z64" \
  "$comparison/candidate/pinch64" "$comparison/candidate/pinch64" \
  > "$comparison/rsp-blocks.json"
```

Without `--rsp-blocks` the child inherits the environment, so a `native-rsp`
build runs blocks on x86-64 unless `PINCH64_NATIVE_RSP=0`.
Shared `--arg=--rsp-block-stats` and `--arg=--require-rsp-segment` also
collect RSP evidence. Requiring a segment conflicts with an explicit off arm.

Each execution sample retains `rsp_blocks`, including speculative host work.
`rsp_total_issued` sums the four [successful issue counts](../../docs/TESTING.md#rsp-issue-attribution).
All available totals must match across builds and rounds. The JSON field
`rsp_native_retirement_fraction` uses successful issues as its unit and
divides `issued.generated` by that total. A zero denominator gives `null`.
Without issue counts, including on older block reports, both measurements
are `null`. Neither block clocks nor segment calls establish coverage.
The comparator checks the cold cartridge clock limit using issued words
minus `issue_pairs`. Pair counts must match wherever reported, even with
blocks disabled. Host work must fit in `block_words`, including helpers,
generated vector words and discarded leads. At most two words fit per
block clock. A pair cannot cross a block boundary or include a delay slot.
Generated vector work can run without a scalar segment.
Each direct J resolved by a block exit needs a committed slot. A block holds
at most one such J, except on the Fast engine, whose longer plans follow
jumps. Such a plan can also replace one that had no helpers. Older executables may
have no vector counters. Subsequent formats added `promotions` with
`product_words`, then `transfer_words`, `sum_words` and `select_words`.
Next came `logic_words` and `move_words` together. The current format adds
`block_words` and `issue_pairs` together. Reports without these counts
retain the one-word-per-clock checks. A dual-issue build without pair
accounting can fail these checks even with matching guest results. Rerun
with both counters to verify that work.
On builds predating generated VMULF and VMACF, `product_words` covers
only VMUD and VMAD.
Before generated VMULU and VMACU, it excludes those two products.
Before generated VADDC and VSUBC, `sum_words` covers only VADD and VSUB.
Before generated MFC2 and MTC2, `move_words` covers only VSAR and VMOV.
Before generated clipping and CFC2, `select_words` excludes VCL, VCH
and VCR and `move_words` excludes CFC2.
Before generated reciprocals, neither `product_words` nor `move_words`
covers the VRCP and VRSQ words.
The available counters must stay consistent across runs of the same executable.
Keep raw samples for helper and jump counts. This aggregate cannot identify
IMEM variants, individual task costs or which instructions survived host
compiler optimization.

### Coordinate a shared Windows benchmark host

Run each synchronous timing batch under the Windows
[named mutex](https://learn.microsoft.com/en-us/windows/win32/sync/mutex-objects)
`Global\Pinch64.Benchmark`. Every cooperating checkout, including one
started from WSL, must acquire the same kernel object. Use native Windows
Cargo in the Windows checkout. Set the three paths before starting.

```powershell
cargo xtask bench windows-lease -- cargo xtask bench run --runs 4 $rom $stock $candidate
```

From WSL use `cargo.exe xtask bench windows-lease -- cargo xtask bench run`
with the same options and Windows paths. Supply a program and its arguments
after `--`. To run a longer batch, pass a program that checks for idle
conditions after acquisition and waits for every child. The launcher holds
the lease until the program exits and returns its exit status. It reports
a busy lease immediately by default. Keep this default for autonomous runs.
Use `--wait-seconds N` before `--` only for a deliberate bounded wait.

Check the host for unrelated work and surviving child processes, including
after an abandoned-owner warning. A launcher crash can leave children
running even when the next process can acquire the mutex.

If the lease or host is busy, defer timing and continue independent work.
Avoid polling or stacking retries. Record the decision being tested, source
and staged binary digests, input, settings, host requirements and rerun
command in the existing handoff. Keep private details local. Reuse a pending
batch only for equivalent questions and inputs. Recheck identity and idle
conditions when capacity returns. A failed run or mismatched observation
needs investigation and cannot be classified as contention.

## Reproduce player and regression results

Use the [Slint desktop player](../../crates/pinch64-slint/README.md) for
standalone work under #10, #11 and #370. Name the installed candidate for
#41 or #1264. Keep SDL, headless and libretro measurements separate.

### Slint diagnostic reports

Choose **Diagnostics…** on Home to check the build and presentation
backend, or pause a game for a session report. Read the preview and save
it to a new local JSON file. Keep reports and input fingerprints private.
Use the [report reference](../../crates/pinch64-player/README.md#reading-a-desktop-report)
for counter lifetimes, missing fields and failure categories.

The first preview installs a rendering notifier to identify the UI
graphics API. On FemtoVG in Slint 1.19.1 the notifier adds a flush on
subsequent redraws until process exit. Label `--qpc` intervals between
such reports as instrumented. Keep that condition the same across the
comparison. Use fresh processes without a preview to measure normal play.

### Compare paced sessions

Use a fresh process per observation with `PINCH64_INPUT_DIGEST=1`.
Play one uninterrupted timeline from launch to the final pause. Discard
runs with interim pauses, restarts, state loads or an earlier Diagnostics
preview. Pausing can change pacing and audio even when the totals match.

Use the same cartridge revision, starting progress, controls and route.
Fix the host, devices, cache conditions, RSP path and picture scale.
Collect a complete worker window of at least one guest second. Pause at
the same request boundary and save the report in each process.
A manual route can miss the boundary. Keep mismatches as rejected trials.

```sh
cargo xtask bench player control.json candidate.json repeat-control.json
```

The [comparator](../../crates/pinch64-bench/src/player) retains each build hash and counters in
capture order. It reports differences from the first sample. It requires
matching input digests, request counts, guest audio batch totals, last
complete worker window duration, phase, backend, save board, controller
modes, Pak choices and memory settings.
For Slint it also matches guest ticks, the engine (fast or exact), the RSP
engine and the effective scale. Use one toolkit and version per comparison.
A Slint report needs an identified Winit presentation path and guest
Vulkan device. The UI and guest renderers can use different APIs.

Both Slint comparisons check and return the [timing record](../../crates/pinch64-player/README.md#reading-a-desktop-report).
The requested and running profiles must match across reports, including
versions and fixed costs. For separate sessions the reader also refuses
any reported restore, even if the game is back on its chosen engine.
Earlier Slint reports without this record can only be used together.
Their result has `timing: null` because the reader cannot establish
the versions or restore history.

Check repeat variation, late work, missing frames, inserted silence,
capacity drops and backlog trims separately.
Active callback demand is required. A paused queue can be empty even
after successful playback. The input digest cannot prove which buttons
the guest read, what it drew or what reached a speaker. Confirm those
observations independently.

### Measure a continuous installed Windows interval

Use the [three route markers](https://github.com/boburning/pinch64/issues/1264#issuecomment-7790325417)
and [two-clock method](https://github.com/boburning/pinch64/issues/1264#issuecomment-7776006917)
on the owner's PC. Use a named installed Windows Slint candidate and the
[worker timing boundaries](../../crates/pinch64-player/README.md#timing-boundaries).
`--qpc` compares two paused reports from one reference CPU session.
It needs the resumed `worker_run` and the advance in session counters.
An earlier restore can precede this interval. Both Slint reports must
agree on the last restore and on `worker_pacing.timeline` where present.
Restart or loading a temporary state between reports invalidates the pair,
even if the final guest clock is ahead. Fast-forward between them does too:
`worker_pacing.uncapped_requests` and slow motion's `slow_requests` must
agree. Older reports can omit these counters on both sides.

Current Slint reports include `guest_ticks`, `rebased_late_ns` and
`remaining_late_ns` together in each `worker_run`. The reader checks the
resumed run's ticks against the change in the guest clock. This catches
a frame-advance step even before the first paced request. Both reports
need a positive session request count, even when the first lacks a
current run. The reader bounds catch-up by sixteen request periods and
267 ms. Actual periods can vary within a run, so these checks cannot
reconstruct each deadline. Earlier Slint pairs without the group use the run
counts and a bound based on peak lag. Check the session and uninterrupted
play yourself in every case. A hold can end before any step and counters
can repeat in another session.

The [earlier installed baseline](https://github.com/boburning/pinch64/issues/1264#issuecomment-7790917686)
has session totals alone. They cannot reconstruct that run’s bursts.

Before each start record the revision, route, endpoints, display mode,
normal controls, cache conditions and planned duration privately. Check for
other workloads, including WSL. Keep the normal window focused, normal
priority and affinity, automatic memory, reference CPU, default RSP,
demand compilation, native resolution and 1×. Use the real unmuted playback
device and listen throughout. Clear diagnostic overrides, including SDL disk
or dummy audio. Neither a callback nor this check can confirm audibility.

| US revision 0 | Setup and separate controls | Demanding interval |
| --- | --- | --- |
| Mario Kart 64 | 150 cc Mushroom Cup, Luigi Raceway. Measure the grid through the opening pack for about 15 s. | Measure sustained traffic separately from the launch burst. Continue on the road for another 6–20 s. |
| Super Mario 64 | Castle approach or course selection as a light control. Keep first movement separate. | Traverse Bob-omb Battlefield on foot for 15–30 s. |
| Ocarina of Time | Separate leaving the house and descending from outdoor movement. | Move through Kokiri Forest toward a hut for 10–25 s. |

Use fresh processes and isolated profiles. For Mario and Zelda start from
copies of earned cartridge progress. Leave original saves alone. Use no
snapshot. From the repository root, run the following in Windows PowerShell.
Use a new private report directory outside the checkout for each pair.
Set `$seconds` before starting. Open the game normally, reach the first
marker, pause and save **Diagnostics…** to `before.json`. Close Diagnostics.
Check that the paused Slint player shows **Resume**. Resolve any card
warning separately before collecting a fresh pair. Press Enter in the
console when prompted and return focus to the player during the five-second
lead. Keep the English UI and the pause menu visible.

```powershell
$exe = Read-Host 'Full path to the installed pinch64.exe'
$gameProfile = Read-Host 'Full path to the disposable profile'
$reports = Read-Host 'Full path to the empty report directory'
$seconds = 15
cargo xtask bench windows-interval --player $exe --profile $gameProfile --reports $reports --seconds $seconds
```

The command acquires the same lease itself. Run it directly. It launches
a new player, checks the first report against the executable digest and
waits for your second export as `after.json`. End the session and close
the player normally even after a failed observation. The lease stays held
until exit. On success, standard output contains JSON with `Qpc`,
`ProcessCpuSeconds` and the computed `Interval`. Prompts go to standard
error. To review the pair offline, pass the five integers from `Qpc` to
`cargo xtask bench player before.json after.json --qpc HZ RESUME PLAYING PAUSE PAUSED`.

The helper uses Windows UI Automation to invoke **Resume** and **Pause**
on that player's window. It requires the enabled **Resume** button again
after pausing. **Review card warning…** cannot acknowledge either check.
You play between the two actions. Check both actions,
visible route markers, movement, response, audio gaps and recovery, save and
clean exit. Keep interruptions, wrong routes, hidden controls or lost focus
as invalid trials. If the helper stops early, check the player and pause
manually. Never pair reports from different sessions. The game, starting
progress and session identity cannot be proven from the reports.

- The five `--qpc` integers are counter frequency, resume request, enabled
  Pause acknowledgement, pause request and enabled Resume acknowledgement.
  Active time lies between the two inner samples and the two outer samples.
  Widen each bound by two counter ticks before converting to seconds.
  This excludes deliberate pauses and report collection and retains stalls.
- Pace divides the advance in guest ticks by 93,750,000 and then by the
  long and short wall bounds. `below` means the entire interval is below
  1×. A bound touching or straddling 1× is `unresolved`. Investigate
  `above` for overspeed or short-window effects. No percentage allowance.
- The final console number is total player process CPU seconds over the
  outer action pair, including acknowledgement overhead. Worker `work_ns`
  measures elapsed work, including blocking. Inspect waits, cost thresholds,
  late bursts, rebases, short pulls, missing or dropped frames, trims,
  startup and recovery silence and failed writes separately.
- In `worker`, compare `rebased_late_ns` (lag absorbed by resets) with
  `remaining_late_ns` (lag at the last completion after any reset).
  A final rebase counts once and leaves zero lag outstanding. A late
  finish without a rebase can leave a short interval below 1× at Pause
  while the worker is catching up. Keep the observed pace unchanged.

Repeat a short deficit on a second crossing or a longer stretch. If no
clear failure appears, extend each demanding route to at least a minute of
continuous representative play and repeat in a fresh process. A repeated
deficit, audible failure or lost progress prevents a pass. Keep the save,
exit, cold reopen and fresh-action proof alongside the route evidence.
An accepted report pair alone cannot qualify [#1264](https://github.com/boburning/pinch64/issues/1264).

### Carry ordinary progress through a fresh process

For the [first-star route](https://github.com/boburning/pinch64/issues/31#issuecomment-7732824199),
use a private, canonical Super Mario 64 NTSC-U revision 0 image and two
[headless scripts](../../docs/TESTING.md#headless-cartridge-field-runs).
Earn the star on a blank file and choose Save & Continue. In the second
script load File A and perform a known action in a course. Specify the
complete save SHA-256 after each objective from independently inspected
progress, including unchanged slots. If the save stays unchanged, also
supply `--render --resume-rgb HEX` for the expected final resumed scanout
on the tested renderer. Choose a frame that distinguishes a missed action.
Use `--expansion-pak` for the 8 MiB route.

The following public example uses the pinned Rust toolchain. The authored guest
increments the erased SRAM word to zero, then to one after restart. The
other 32,764 bytes stay erased. It polls A on the first boot and B on return.
Run from the repository root.

```sh
work=$(mktemp -d)
cargo build --locked -p pinch64-headless
rustc --edition 2024 crates/pinch64-desktop/examples/four-port-probe.rs -o "$work/probe"
"$work/probe" --count-sram > "$work/counter.z64"
printf '0 0x8000 0 0\n1 0x0000 0 0\nend 3\n' > "$work/earn"
printf '0 0x4000 0 0\n1 0x0000 0 0\nend 3\n' > "$work/resume"
cargo xtask bench cold-return target/debug/pinch64 "$work/counter.z64" \
  --timeout 60 --poll 1 40000000 \
  --earn "$work/earn" 3 8aad8d140170d87a9ec2b748f22aa5b2428a2151579094da3f4693dc97863921 \
  --resume "$work/resume" 3 5c74a86aa53ac33571c2d95e0beaddf1ac8c7a808c1b219abd08148039015ecd
```

`--poll` names a one-based request in the second process. Its last port-one
reply must match the four non-neutral Joybus bytes supplied in hex. Changing
the expectation to `80000000` must fail. The save check requires completed
writes and verifies the file mounted on reboot and preserved on disk.
On timeout or Ctrl+C, the runner stops the child before cleaning up the
temporary directory. A poll proves the controller was
read. Use a missed-action control to establish an input-dependent objective.

This checks the headless cartridge session. Verify play, exit and a fresh
action after reopening in Slint and in RetroArch separately. Preserve
the original scope of earlier Qt results.

### Test gameplay with a TAS recording

Use an existing tool-assisted speedrun (TAS) to reach a specific input,
graphics, audio or execution boundary that would be costly to navigate.
Prefer an authored [public case](../../cases/README.md) for hardware semantics,
a short script for a known input sequence or an isolated save for a late scene.
Choose **one** relevant workload. Skip gameplay during routine setup and CI.
The recording supplies inputs. Establish correctness independently under the
[testing contract](../../docs/TESTING.md#evidence-and-independent-expectations).

#### Prepare a replay

The offline checks need no cartridge, movie, account or renderer.

```sh
cargo test --locked --profile dev -p pinch64-bench -- m64 poll::
cargo test --locked -p pinch64-headless --test cartridge_run poll_input
```

For gameplay use a trusted checkout, [isolated build output](../../docs/DEVELOPMENT.md#build-output-cleanup)
and [working Vulkan](../../docs/DEVELOPMENT.md#parallel-rdp-fixtures). Use
the same steps locally or in a configured cloud environment. Keep public
recording retrieval separate from [authorized private inputs](#private-test-inputs).
Missing media, recording, renderer or build capability leaves the run untested.
Report the specific gap and run the independent checks you can.

```sh
git submodule update --init third_party/parallel-rdp-standalone
cargo build --locked --release -p pinch64-headless --features rdp
```

Keep the target for the runs. Set `TAS_EXE` to the absolute release `pinch64`
path and `TAS_ROM` to an authorized cartridge file. This build uses reference
CPU and RSP. Use a trusted private directory `TAS_HOME` outside all checkouts.
The POSIX shell examples assume the repository root. Quote paths with spaces.

#### Choose a recording

Use the [SM64 opening or castle approach](#probe-one-archived-super-mario-64-opening)
for boot or movement. For the following cases use [`cargo xtask bench m64`](../../crates/pinch64-bench/src/m64.rs).
All start cold with 4 MiB, one controller on port one, no accessory and
erased media where applicable. These are Pinch64 settings. Original
plugin, memory and save assumptions can differ.

| Case and source | US DAT and save | Requests and reads per process | Isolated control and final scene to check privately |
| --- | --- | --- | --- |
| `raceway` · [Michael_Fried, Mario Kart 64](https://tasvideos.org/1515S) | 0413, 512 B EEPROM | 2,434 and 951 | Remove B only at samples 260–266, keeping A and X +80. In Mario Raceway Time Trials at 22.86, Yoshi reaches the stripe at speed versus stopped at the brick wall with REVERSE. Both say lap 1/3. |
| `wetrix` · [Comicalflop, Wetrix](https://tasvideos.org/1529S) | 0843, no save | 1,280 and 703 vs 699 | Center X only at 425–435. Active board at 1,150 points versus GAME OVER at 1,130. |
| `smash` · [Blaze, retail Super Smash Bros.](https://tasvideos.org/2077S) | 0722, 32 KiB SRAM | 1,100 and 1,088 | Remove A only at 990. Hyrule Castle at 04:58, green Link at 0%, red CPU Link at 10% versus 0%. Pinch64 selects Link despite the author's Yoshi route. |

**Acquire once.** Use the submission's Download link or a verified local
copy. Keep the original ZIP or raw M64 as the private cache. Record the
source, authors, [TASVideos license](https://tasvideos.org/SiteLicense)
(CC BY 2.0), member and reported `movie_sha256`. Never execute downloads.
For example, after choosing 1515, fetch that file alone where permitted.
Use a new directory, no credentials and a client enforcing the size cap.

```sh
umask 077
cache=$(mktemp -d "$TAS_HOME/1515.XXXXXXXX")
TAS_MOVIE="$cache/1515.zip"
curl -q --proto '=https' --fail --silent --show-error --max-time 30 --max-filesize 4194304 \
  --output "$TAS_MOVIE" 'https://tasvideos.org/1515S?handler=Download'
cargo xtask bench m64 "$TAS_MOVIE" --case raceway
```

**Replay offline.** Set `TAS_MOVIE` to the cached file. Each invocation
rechecks the SHA-256 pin of the entire M64. A changed upstream file needs
separate investigation. Use a new output name and substitute the chosen case.

```sh
cargo xtask bench m64 "$TAS_MOVIE" --case raceway --run "$TAS_EXE" "$TAS_ROM" "$TAS_HOME/raceway"
```

This runs positive and control twice each, 480 seconds maximum per process.
On shared WSL2 llvmpipe the four runs took about 218 s for Raceway, 308 s
for Wetrix and 126 s for Smash. Cached preparation took under 0.1 s.
**Inspect** `positive.ppm`, `control.ppm`, `repeat.ppm` and `control-repeat.ppm`
against the table. The command verifies fresh final RGB, actual replies,
the first changed read and scanout, counts and repeatability. A hash change
alone cannot identify a scene. Reject ambiguous or equally advanced controls.
Check the logs and unfinished media activity. For an equivalent build add
`--baseline "$TAS_HOME/raceway"` and change the destination. See
[frozen comparisons](#compare-a-frozen-run).

#### Try a different recording

1. Start with a concrete question, matching local game and a short objective.
   Use [TASVideos](https://tasvideos.org/) or its [API](https://tasvideos.org/api/index.html).
   Find the public ID in the [N64 games list](https://tasvideos.org/api/v1/games?Systems=N64&PageSize=100&CurrentPage=1&Fields=Id,DisplayName).
   Advance the page as needed. Substitute the ID in the following queries.
   Query [submissions including rejections](https://tasvideos.org/api/v1/submissions?Systems=N64&Games=921&PageSize=25&CurrentPage=1)
   and [publications including obsolete runs](https://tasvideos.org/api/v1/publications?Systems=N64&GameIds=834&ShowObsoleted=true&PageSize=25&CurrentPage=1).
   Follow the submission ID to `https://tasvideos.org/{id}S`. Check author notes and credits.
   API start types can be missing. Rejected 1515 fits this tool while a
   published BK2 for the game does not. Respect source rules and request
   limits. Never send local identifiers or automate archive collection.
2. Inspect the selected local file and the game separately. Use
   `cargo xtask bench m64 "$TAS_MOVIE" --changes` for changes
   indexed by **sample** and `cargo xtask bench survey identify "$TAS_ROM"` for
   canonical identity. Confirm revision and initial state independently.
   The helper requires a direct verified DAT match and matching title, CRC
   and country. Check byte order if external hashes differ. Movie filenames
   and headers alone cannot establish identity.
3. Accept a raw [M64](https://tasvideos.org/EmulatorResources/Mupen/M64) or
   a plain flat single-member ZIP, up to 4 MiB each. Only v3, 60 Hz,
   power-on, one port and no Pak. Convert at most 2,048 declared words,
   excluding reported trailing bytes. Preserve both button bytes and signed
   axes as recorded. Verify the menu direction for each pairing. With
   N-Rage Direct-Input8 1.60 on 1515, negative Y at 76 reached Time Trials
   and the map selection showed Mario Raceway. The other accepted label
   is TAS Input Plugin 0.6.
   Decline unknown plugins, reserved bits, resets and unsupported setups.
4. Pin the reviewed whole movie in `TAS_SHA256`. Pick a bounded request count,
   observable consequence and one mutation **before** running. For example,
   this exploratory [Duke Nukem 64 submission by Mitjitsu (AKA)](https://tasvideos.org/1675S)
   uses DAT 0196 with no save and centers X only at 668–774. Look for the
   rooftop heading and explosion relative to the building. Its M64 pin is
   `2633f35707e4047f56eebe6d57ecef05edd38d440558c06ce31580aecbbfd4c3`.

```sh
cargo xtask bench m64 "$TAS_MOVIE" --sha256 "$TAS_SHA256" --trial 0196 none 1120 \
  --clear X 668 774 --run "$TAS_EXE" "$TAS_ROM" "$TAS_HOME/duke"
```

`--trial DAT SAVE REQUESTS` runs once per arm, positive only without `--clear`.
See `--help` for supported saves, buttons and axes. Indices start at zero,
ranges include both ends. Use `--expansion-pak` for a justified 8 MiB trial.
Use short trials to verify preconditions or reduce investigation cost.
For example, use the Raceway pin with `--trial 0413 eeprom4 521` to inspect
Time Trials and 655 for the map. For Wetrix, 650 requests with the same X
control show the first placement at the left edge versus center. Keep the
longer case for differing read counts and game over.

Require a single read on the first changed request. Inspect `input.error` on
refusal and discard the session. Retain the first differing
request, read, guest tick, last agreement and actual replies. Distinct inputs
within one request, a hidden third read or exhaustion are playback limits.
Never retime, append neutral words or relax an assertion to make a movie work.
Keep unmet input or interchange needs with [#421](https://github.com/boburning/pinch64/issues/421).

Before keeping a regression, check prior navigation and equivalent starting
conditions, inspect the consequence of the isolated change, repeat both
arms in fresh processes and obtain independent reproduction. Keep it only
for distinct, useful coverage at reasonable cost. Prefer a cheaper replacement
when it proves the same thing.

### Probe one archived Super Mario 64 opening

Use the [#38 Start control](https://github.com/boburning/pinch64/issues/38#issuecomment-7823272884)
to check cold boot or an early rendered transition. Use the longer
[castle movement check](#check-castle-movement) for sustained analog control.
Follow [replay preparation](#prepare-a-replay) above.

Set `TAS_ROM` to an authorized direct US image (big-endian DAT 0717).
Set `TAS_MOVIE` to an existing local raw copy of the
[pinned US 120-star recording](https://github.com/TimeTravelPenguin/SM64TASArchive/blob/cac7c52668ffe0c1f18488e03836cf4d7fb9c4ac/Full%20Game/120%20Stars/01h20m41s52ms/120%20Stars%20(U).m64),
or download [that file alone](https://raw.githubusercontent.com/TimeTravelPenguin/SM64TASArchive/cac7c52668ffe0c1f18488e03836cf4d7fb9c4ac/Full%20Game/120%20Stars/01h20m41s52ms/120%20Stars%20(U).m64)
once. See the [2012 submission and credits](https://tasvideos.org/3772S).
The helper verifies all 562,892 bytes by SHA-256 and uses only the first 2,048
[M64 samples](https://tasvideos.org/EmulatorResources/Mupen/M64).

**Run offline.** Use a trusted private directory outside all checkouts. The
examples use a POSIX shell and assume the repository root.
Use a fresh output name each time. Both checks use cold boots, 4 MiB,
erased EEPROM, port one only and no accessories.

```sh
umask 077
work=$(mktemp -d)
```

Choose the opening below or go straight to [castle movement](#check-castle-movement).

```sh
cargo xtask bench sm64-m64 "$TAS_MOVIE" --run "$TAS_EXE" "$TAS_ROM" "$work/base"
```

Three processes run 1,280 requests each with a 240-second deadline per
process. The two
[read-indexed scripts](../../docs/TESTING.md#controller-observations-and-read-indexed-input)
differ only at Start (zero-based sample 117). Both retain A at 135. Every
reply must match the corresponding sample in order. Earlier observations and
the Start read time must agree. The repeat must reproduce all positive fields.
A successful command still requires **private scene inspection**. Check
`positive.ppm` and `repeat.ppm` for Peach’s invitation and `control.ppm` for
the title with Press Start. A blank, unclear or equally advanced control
cannot qualify the route. Inspect logs, audio completeness and unfinished
save activity separately.

#### Check castle movement

Use the same preparation and a fresh private output directory. Skip the
opening run. The following command replays the [archived stick movement and
centered control](https://github.com/boburning/pinch64/issues/38#issuecomment-7825500958)
and repeats each in a new process.

```sh
cargo xtask bench sm64-m64 "$TAS_MOVIE" --run "$TAS_EXE" "$TAS_ROM" "$work/castle" --castle
```

Allow about seven minutes total on a shared WSL2 llvmpipe host. Each process
gets 3,840 requests and a 480-second deadline. Sample and request indices
start at zero. The control centers both axes from sample 1,611 onward,
keeping every button. Each case must deliver 1,774 samples in order,
counting both replies to a double read. Earlier fields must agree and the
first different reply must occur at request 3,514 at the same guest tick.
The first changed scanout must be at 3,584. Later poll times can differ
between cases. Each repeat must match every field of its own case.

**Inspect all four final images privately.** In `positive.ppm` and `repeat.ppm`
look for Mario airborne against the castle façade above the entrance.
In `control.ppm` and `control-repeat.ppm` he should be standing on the starting
path near the lawn and sign. The helper checks the final renderer capture
and RGB digest. It cannot identify the scene. Unclear images or the same
progress in both cases leave movement unqualified. This check stops short
of establishing door entry.

#### Compare a frozen run

For a candidate with the same configuration and renderer, use the same helper
and recording, passing the new executable and a new destination. For castle
movement keep `--castle` and use `--baseline "$work/castle"`. For the opening
use the following command.

```sh
cargo xtask bench sm64-m64 "$TAS_MOVIE" --run "$candidate" "$TAS_ROM" "$work/candidate" --baseline "$work/base"
```

Keep the baseline directory unchanged. Both helpers check frozen script
bytes, every field including poll timing, final state, audio and save
evidence. A new read cadence can
preserve the received bytes and still fail that comparison. Never retime a
candidate. Keep inputs, JSON, logs, images and local paths private. Record
revisions, build options, device, elapsed times, counts, script and reply
digests and first discrepancy privately. Preserve needed evidence outside
temporary storage before cleanup. Share only cleared observations on #38.
This does not establish Mupen synchronization, other backends or compatibility.

#### Diagnose a frozen neutral schedule

The older `--seed` experiment separately asks whether a neutral schedule
predicts every replay poll count. It still [fails at request 519](https://github.com/boburning/pinch64/issues/38#issuecomment-7822990319)
on the historical 640-request baseline despite matching the first 174 samples.
The read tick first changed at request 483. The poll count first changed at
519 during a long neutral stretch. The seed check tests counts, while
`--baseline` compares the full observations of equivalent runs.
Keep that failure. To investigate, use a separate fresh directory, choose a
fixed window in advance and stop at the first failure. Here `movie`, `rom`
and `work` are private paths, with a renderer-enabled `pinch64` on PATH.

```sh
pinch64 cartridge run --render --controller-polls --input-digest --fields 384 \
  --format json "$rom" > "$work/seed.json"
cargo xtask bench sm64-m64 "$movie" --seed "$work/seed.json" \
  --write "$work/scripts"
pinch64 cartridge run --render --controller-polls --input-digest --fields 384 \
  --input "$work/scripts/opening.txt" --scanout "$work/opening.ppm" \
  --format json "$rom" > "$work/opening.json"
cargo xtask bench sm64-m64 "$movie" --seed "$work/seed.json" \
  --replay "$work/opening.json"
pinch64 cartridge run --render --controller-polls --input-digest --fields 384 \
  --input "$work/scripts/without-start.txt" --scanout "$work/control.ppm" \
  --format json "$rom" > "$work/control.json"
cargo xtask bench sm64-m64 "$movie" --seed "$work/seed.json" \
  --replay "$work/opening.json" --control "$work/control.json"
```

A request without a poll offers the next sample without consuming it.
Two polls must agree. Partial replies, hidden middle replies and a window
missing Start or exhausting the prefix stop the probe. Freeze the seed, counts
and scripts before any comparison. The control may diverge after Start.

### Resume a headless comparison

Use two stable executable copies and a trusted, private local directory
on a filesystem with hard links. Run again with the same arguments after
an interruption. Adding or reordering images preserves earlier matches.

```sh
cargo xtask bench sweep --cache "$comparison/matches" --fields 120 --timeout 60 \
  "$comparison/base/pinch64" "$comparison/candidate/pinch64" \
  "$comparison/idle.z64" "$comparison/tone.z64"
```

Before hashing an image, the sweep checks the loader's 4 KiB to 252 MiB
size range and requires complete swap units. The raw dump identifies the
checkpoint. The canonical big-endian digest identifies the cartridge in
each report.

Each fresh case uses the same v2 comparison as `cargo xtask bench run`, including
input digests, port observations, audio, state and save evidence. Use
`--input SCRIPT` for a shared route. For compiled RSP blocks, supply
one `--rsp-blocks` choice per build. Enabled blocks require generated work. For rendering, pass `--renderer "$device"` with the exact
`renderer` string from a fresh `cartridge run --render --format json`
preflight on this host. Both builds must name it and produce scanout.

Only matches get a checkpoint. Failures exit nonzero and retry on the next
run. The key covers the executable files, image, script, compiled benchmark
tool, options, host identity and renderer settings. A changed checker
executable starts a fresh set of matches, including after the migration
from script-based checkpoints. Keep inputs fixed throughout.
Use a fresh directory after an external runtime or driver change, for
independent verification, or if a checkpoint is damaged. Skips do not
launch the programs or recheck the actual device. No wall times are reused.
Keep stderr private because a failing child can report paths or inputs.

### Compare one route on two machines

A [route](../../docs/TESTING.md#routes) waits for the picture, so one route
file can run on two machines whose guest timing differs. `cargo xtask bench route compare`
reads the JSON report of each run and compares the request at which each
named action matched. The [Rust reader](../../crates/pinch64-route/src/lib.rs) runs
offline from these reports, without an emulator, renderer or game. Run
`cargo xtask bench route --help` in the checkout for all five readers.

```sh
pinch64 cartridge run --fields 9000 --route play.route --render \
  --format json IMAGE.z64 > "$work/reference.json"
cargo xtask bench route compare --align title --window 30 \
  "$work/reference.json" "$work/candidate.json"
cargo xtask bench route compare --align title --counts-only \
  "$work/reference.json" "$work/candidate.json"
```

Run the same route file and image on the other machine in the same way.
Each input is the whole report as `--format json` prints it, one JSON
document of at most 64 MiB. A run whose route did not complete exits
nonzero and still prints its report. The first file is the reference
and the second the candidate. The tool takes that order from the command
line. From the report it reads `format`, `version`, `cartridge_sha256`,
`input` and `route`, and the launch settings named below.

`--align NAME` names the first action in play. Its offset is the
candidate's request minus the reference's, and the tool takes it from
every candidate request. What remains for each other action is its
`difference`, positive when the candidate is later. A named alignment
action leaves out the actions that happened before it in the reference:
those the reference matched at an earlier request than the alignment
action's, wherever their lines are in the route file. A mark above a wait
in the file can be seen after it, and is then judged. An action that the
reference matched at the alignment action's own request is judged, and so
is one that the reference never matched, since it has no place in time.

Without `--align` the alignment action is the one that both runs matched
with the earliest request in the reference, the first of them in the file
if several share it. Nothing is left out then: an action that the
reference matched earlier is one the candidate did not match, and it
fails as below.

`--same-actions` also compares the reports of two route files, which the
tool otherwise refuses. Use it for a route and a copy of it with idle
requests added, the check that a route
[does not hang on one request](../../docs/TESTING.md#routes):

```sh
cargo xtask bench route compare --same-actions --align title \
  "$work/reference.json" "$work/idle-copy.json"
```

The two files must list the same actions: the same names and kinds in
the same order, for the same image and grid. Anything else is refused as
without the option. The verdict and the counts are those of one file.
The table then has a `Candidate route SHA-256` line after the
reference's, JSON has `route_files_differ: true` and
`candidate_route_sha256`, and the last line ends with `, route files
differ`. With `--counts-only` the line and JSON `route_files_differ`
remain, without a digest. The tool reads no route file, so it cannot say
how far the input of the two is the same: a pass says only that the same
named actions came within the window. With one route file the option
changes nothing, and without the option the output is as before.

`--earlier` is for a candidate that is meant to run faster, such as a
run with time costs lowered. An action may then come any number of
requests sooner than the reference. A later one must still be within the
window. A pair of actions that changed order fails with `order_changed`,
where the plain comparison only counts it. Actions that the candidate
has at one request have not changed order. An action sooner than the
window that the candidate matched at its armed request fails with
`earlier_at_arming`: its picture was already showing, so nothing says
that the candidate reached it. The option sets no lower bound. A pass
with it does not show a frame rate, and does not show that a sooner
picture is the same moment of play. With a named alignment action, the
order of the actions it leaves out is not judged. JSON then has
`earlier_allowed: true` and an `earlier` count, and the last line prints
the count. The reference is still the exact machine's run of the same
route file. Without the option the output is as before.

| Verdict | Meaning |
| --- | --- |
| `aligned` | The alignment action, matched in both runs. |
| `within` | Matched in both, and the difference is at most `--window` requests (default 30) either way. |
| `outside` | Matched in both, and the difference is larger. |
| `earlier` | With `--earlier` only: matched in both, and the candidate is sooner by more than the window. |
| `not_reached` | The reference matched it and the candidate did not. |
| `reference_missing` | The reference did not match it. |
| `not_judged` | Left out by a named alignment action, or matched in both when the alignment action was not. |
| `alignment_unmatched` | The alignment action, not matched in both runs. |

The comparison passes only when all of these hold:

- the reference route's `status` is `completed`, since any other run is
  not a scoring run;
- the candidate's is not `wait_timed_out`, `budget_exhausted`, `halted`
  or `interrupted`. Each of those runs stopped before its route ended,
  even one that shows every action matched, and the failure names the
  status. A candidate whose route reached its end with `mark_missed` is
  reported and fails only through its actions;
- the alignment action matched in both runs and at least one action is
  judged;
- neither run matched the alignment action at its armed request
  (`alignment_at_arming`). That request says when the action was armed
  and not when its picture appeared, so the offset and what a named
  alignment leaves out would rest on no measurement. Arm the alignment
  action before its picture can show, or align on another action;
- no judged action is `outside`, `not_reached` or `reference_missing`;
- with `--earlier`, no pair of actions changed order and no `earlier`
  action was matched by the candidate at its armed request.

The rest is reported and never judged, because without `--earlier` the
gate this serves is the window alone:

- The `ticks` column is the same aligned difference in guest ticks.
- `order inversions` counts the pairs of actions that the reference has
  in one order and the candidate in the other, among the alignment action
  and the `within`, `earlier` and `outside` actions. Two actions at one
  request in either run are no inversion. Two actions can change places
  and both stay within the window, so a changed order does not fail
  unless `--earlier` is given. The table and
  JSON `order_pair` name the first such pair: the first action in the
  reference's order that the candidate has before an earlier one, and
  the earlier action that the candidate has last.
- `setup differences` counts the launch settings that differ between
  the two reports, and the table and JSON `setup_differences` name
  them: `expansion_pak`, `buffered_eeprom`, `render_scale`,
  `vi_gamma_dither`, `wider_view`, `renderer`,
  the `cheats` file, the `patches`, the starting `save`, each port's
  Pak in `paks`, `disk_drive`, whether a `disk` is inserted, the `mouse`
  port, and whether there is an `sd_card`, `voice_unit`, `snap_station`
  or `is_viewer`. The image must be the same, but a cheat or a starting
  save makes another machine of it, and the comparison goes on and says
  so. The execution engine and the host are not settings here. Values
  are compared and never printed.
  The [wider view](../../docs/TESTING.md#launch-hardware-and-report-fields)
  changes what the guest draws and when. The optional `wider_view` must
  be `true` if present. Audio comparisons and all five runs of a save
  check need the same view. Sweeps, cold starts, poll replays and surveys
  request the standard view and refuse this marker.
- `timing` compares the [guest profiles](../../docs/TESTING.md#guest-timing)
  separately from launch settings and action verdicts. It is `same` for
  identical effective histories, `different` for different profiles or
  handover points, and `unknown` if either run has no history. A request
  for fast timing can leave the whole run on exact timing.
  `timing_requests_differ` compares the requests when both are known.
  The full table shows each request and boundary. Full JSON keeps the
  records as `reference_timing` and `candidate_timing` when present.
  Counts alone omit names, costs and boundary details.
- `not judged` counts the actions with that verdict, so the last line
  shows what a named alignment action left out.

The last line has the verdict, the reasons for a failure, both route
statuses, the counts, the largest absolute difference among `within`,
`earlier` and `outside` actions, the window and the timing comparison.

```text
Route comparison pass: reference completed, candidate completed, judged 3, within 3, outside 0, not reached 0, reference missing 0, not judged 1, largest difference 8, matched at arming 0, order inversions 0, setup differences 1, window 30, timing different, timing requests differ
```

`--json` prints the same facts as one `pinch64-route-comparison` version
1 object. `--counts-only` prints that line alone, or its JSON members
alone.

The note `at_arming reference`, `candidate` or `both` (JSON `at_arming`)
marks an action whose `request` equals its `armed_request` in that
report. Its picture was already showing when the action was armed, so
the request says when it was armed and not when the picture appeared,
and its difference is [no measurement](../../docs/TESTING.md#routes) of
the machines. The comparison does not fail on it. `matched at arming`
counts these among the alignment action and the `within`, `earlier` and
`outside` actions, the ones whose requests the verdict uses. A pass with a count
above 0 rests partly on arming times. On the alignment action the note
fails the comparison, as above. Change the route to arm that action
before the earliest request at which its picture can show, and run both
machines again.

The exit status is 0 for a pass and 1 for a failed comparison. It is 2
for a usage error or files that cannot be compared: a file that is not a
version 2 report of a `--route` run, a member of the wrong type, reports
of different route files without `--same-actions`, of different images
or grids, different action names or
order, an `--align` name the route does not have, or a `--window` that
is not a decimal number without a sign or a leading zero. It is also 2
for a report that the route runner cannot have written: a matched action
without its `last_request` or with one before its `request`, ticks that
go back within a boot, a route that reached its end with a wait unmatched or a mark
pending, `completed` with a missed mark or `mark_missed` without one, a
wait that timed out under a status other than `wait_timed_out` or
`halted` or that status without one, an action armed after a wait that
did not match, or one armed before the wait before it was over. If
either the run or its route has `timing`, both copies must agree and use
known profiles, costs and versions. A switch must agree with the request,
guest clock, resets, final engine and timing contract. Every field must
follow the previous clock unless the history and Snap Station both
record a reset before it. Matched actions must fit the recorded fields
and agree with their ticks. Older reports without either copy remain
comparable with unknown timing and the original action clock check. A refusal
names the reference or candidate report and, where it applies,
an action by its position. It prints no path, name or digest.

A pass is evidence within the window, or with `--earlier` up to the
window on the later side, and the route's own picture tolerances only: these actions happened this many requests apart after
alignment. It is never exact evidence and never evidence that
either machine is accurate. A difference says that the machines differ,
not which is right. The reports of a private game, the table and the full
JSON name the route's actions and digests, so keep them private. Report
only the `--counts-only` line or object, which has no action name and no
digest, as an authorized aggregate count.

The tool's own tests compare hand-written reports. The headless test
`the_route_comparison_reads_the_reports_of_two_machines`
([route tests](../../crates/pinch64-headless/tests/cartridge_run/route.rs),
in the rendered test run) saves the reports the command prints for one
route on the public question guest and on the same guest with a cheat
that makes it ask eight fields later. The test reads both files with
`pinch64-route` and checks the detailed and aggregate results. The
actions after the question are eight requests apart, so a window of 8
is within and a window of 7 is not. The route's first mark shows from the
request it is armed at, so the default alignment on it fails by that
rule with those counts, and the same route without that mark passes.
Aligned at the question, the mark above it in the file that the
reference matched at the same request is judged, and the cheat is the
one launch setting that differs. A copy of the route with one idle
request more before its press, run on the first machine, is compared
with `--same-actions`: its answer is one request later, so a window of 1
is within and a window of 0 is not, and each line ends with `, route
files differ`. The rendered control uses the reader as a test dependency.
The [command tests](../../crates/pinch64-bench/tests/routes.rs) exercise
the executable separately, including refusals and private diagnostics.
Run `cargo test --locked -p pinch64-route` and
`cargo test --locked -p pinch64-bench --test routes` without a GPU.

### Compare audio in play

For the [base runtime check](../../docs/audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime),
record the Exact reference **at the candidate's revision**. Use the
[same route and image](#compare-one-route-on-two-machines) and keep the
builds, launch settings, device and reports in the private evidence.
Before scoring, specify the first action in play, how many fields to skip
after its onset (default 0) and how many fields to measure. For example,
to count the first 600 fields after the action in each run, use

```sh
cargo xtask bench route audio --align begin --skip 0 --fields 600 \
  "$work/reference.json" "$work/candidate.json"
```

Each file is one completed v2 route report under the action comparer's
input limits. The image, route file, grid, action names and kinds in order,
and the launch settings compared by that tool must agree. The alignment
action must first match **after** arming. Use its first matching picture,
including for a hold. Matches must fit their run's timeline and the same
action must have the same hold length when matched in both. A reference
with a `timing_contract` must say `exact`. An explicit fast engine also
disqualifies a reference, even with an old `exact` label. Older v2 reports
can lack both, so always check the builds. Audio up to and including the alignment
request is outside the span. Every subsequent request up to its end must yield
a field, even during the skip. Never shorten a span to fit a run.

Count guest stereo frames. A request with `audio: null` delivered zero.
The reader checks the rate segments against each capture and reconciles
the run's total and incomplete flag with all requests. It refuses missing
records, incomplete capture in the measured span and a zero reference
count. Pre-play and later frames never enter the difference.

The JSON gives the skip, field count, both frame counts, the candidate
count minus the reference count and `timing` for the two runs as above.
With equal field counts, the one-percent
test on frames per field passes when 100 times the absolute difference
is at most the reference count. Exit 0 means within this limit, 1 means
outside it, and 2 means usage error or insufficient evidence. Share only
authorized aggregate counts. Verify build provenance and the span in play
separately. This result says nothing about PCM equality, playback quality,
action timing, save recovery or the other gates.

The [rendered test](../../crates/pinch64-headless/tests/cartridge_run/route.rs)
`route_audio_counts_only_the_second_transfer` boots a public guest under Exact and fast timing.
It sends 512 silent stereo frames while the picture is black and 4096
after the picture goes white. Each run must report 4608 frames, and the
comparison aligned on white must count exactly 4096 on each side.

### Measure emulation-thread CPU in play

The [research writer](https://github.com/boburning/pinch64/blob/f92b2b5ba706b02fbde1fc0b290919513335368d/research/pinch64-hybrid/src/lib.rs#L315-L383)
on #1838 has an opt-in clock. Use an authorized Linux research build
with `rdp,hybrid` and the prescribed arm settings. Main has no such
writer. In a private directory, save both streams of **one process**
separately, without appending, filtering or combining runs. For example,
with the build, settings, budget and span chosen in advance, run

```sh
PINCH64_FIELD_CPU=1 "$research" cartridge run --render --fields "$budget" \
  --route "$route" --format json "$image" >"$work/run.json" 2>"$work/run.stderr"
cargo xtask bench route thread --align begin --skip 0 --fields 600 \
  "$work/run.json" "$work/run.stderr"
```

Keep the command, build identity, settings, host, device, exit status and
hashes of both files together. The log has no request numbers or run ID.
The reader cannot detect a different run of the same length or prove that
the clocks worked. Check provenance and successful capture separately.
Keep raw evidence private. Share only authorized aggregates.

Use the [audio check's field span](#compare-audio-in-play) on a completed
v2 route. The reader requires one eleven-number `fieldcpu` line per
request, even outside the span. It ignores other diagnostics without that
tag. Each file is limited to 64 MiB. Missing or malformed records,
non-advancing clocks, backward cumulative counters and unusable spans
give exit 2. Exit 0 means a measurement was read.

The [sample point](https://github.com/boburning/pinch64/blob/f92b2b5ba706b02fbde1fc0b290919513335368d/crates/pinch64-headless/src/run.rs#L1356-L1416)
follows a request and its audio drain, before inspecting its picture.
Subtract the sample at onset (or the last skipped field) from that at
the last counted field. The writer subtracts the thread CPU spent
hashing PCM and RGB. Other work between samples, including route
observation and logging, remains. Use `thread_cpu_ns` divided by `fields`
for comparisons. The displayed `thread_cpu_ns_per_field` rounds to the
nearest nanosecond, halves up. `monotonic_ns` is the separately sampled
elapsed interval. Investigate `cpu_exceeds_monotonic` and check the host
clocks before drawing any speed conclusion.

This measures only the emulation thread. The process remainder cannot
identify runtime helpers. The origin counter cannot establish distinct
pictures. Helper CPU, renderer work, equal work, ordered rounds and the
interval in the [base runtime gate](../../docs/audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime)
need separate evidence.

### Check a save made in play

For [§7](../../docs/audits/2026-12-22-native-builds-proposal.md#7-the-base-runtime),
use `cargo xtask bench route save` on five private v2 reports. This is an untimed check
of an ordinary EEPROM, SRAM or FlashRAM save, or of a
[Controller Pak](#carry-a-controller-pak) with `--pak PORT`. Keep the
game, scripts, routes, saves, reports, pictures and command lines private.
Use a fresh private scratch directory and disposable copies of any initial
save.

Before scoring, fix the candidate and Exact builds at the same revision,
the hardware and starting media, two actions bracketing the save in play,
and a cold-boot route with **one mark** for the progress the game should
recognize. Use a picture specific to that progress, such as the resumed
level, and independently review its meaning. Arm the mark before that
picture can appear. Give both boots the same controller script within
the route, with no waits, and end after the observation window.

1. Run the candidate's [route](../../docs/TESTING.md#routes) with
   `--render --format json --route-script-out play.script`. Keep the
   report as `play.json`. Read the two actions' zero-based `request`
   values. Add one to each for the two `--fields` counts below. Use
   the first picture of a hold. Both actions must match after arming.
2. From the identical start, run the candidate twice with
   `--input play.script` through those requests, inclusive. Use the same
   observation options throughout. Avoid per-request host timing, since
   every recorded row must equal the corresponding row of `play.json`.
   The script digest, image, setup and initial save must also agree.
   Both files must be written with `save.busy` false. That flag covers
   accepted EEPROM and FlashRAM programming. The reader compares committed
   bytes. It cannot rule out an SRAM transfer in flight or date the start
   of a write. Choose settled points and verify the game has finished saving.
3. On Exact, start a fresh process with each export in turn. Hold
   everything else fixed, including clock, other storage, renderer and
   launch flags. Record `--input-digest` on both runs. Inspect exit
   status and stderr. The earlier save should give only the expected
   `mark_missed` (exit 1). The later save should complete (exit 0).
   Neither run should use a state file.

Here is the sequence for an erased start with the default hardware.
Run it in the scratch directory, using absolute paths for the tools, the
checkout (`repo`) and the image. Set `before` and `after` from step 1
before the script replays.

```sh
"$candidate" cartridge run --render --format json --fields 9000 \
  --route play.route --route-script-out play.script "$image" > play.json
"$candidate" cartridge run --render --format json --fields "$before" \
  --input play.script --save-out before.sav "$image" > before.json
"$candidate" cartridge run --render --format json --fields "$after" \
  --input play.script --save-out after.sav "$image" > after.json
"$exact" cartridge run --render --format json --fields 3000 --input-digest \
  --route return.route --save before.sav "$image" > control.json
# Check the expected miss and its reason before continuing.
"$exact" cartridge run --render --format json --fields 3000 --input-digest \
  --route return.route --save after.sav "$image" > reload.json
work=$PWD
(cd "$repo" && cargo xtask bench route save --start begin --end saved \
  --resume continued "$work/play.json" "$work/before.json" "$work/after.json" \
  "$work/control.json" "$work/reload.json")
```

Keep execution settings fixed within the candidate runs and within the
Exact runs. Each script replay must match the route's requested timing
and effective history through its last request. A later switch in the
route does not affect an earlier prefix. With native RSP support, use `--rsp-block-stats` throughout
to compare `rsp_blocks.enabled`. The reports alone cannot prove the mode
when that observation is absent. Use no extra interactions, changes of
accessory, replay checkpoints or GameShark presses.

The reader compares reported committed hashes with what each cold boot
mounted. It checks the same return route, observed pictures from arming,
equal request counts and equal offered controller input. Exit 0 requires
changed, non-erased bytes distinct from the original boot, and a mark
reached only on reload. If the control already showed a full hold of the
same qualifying pictures by the time of the match, the evidence conflicts.
Exit 1 reports a failed condition. Exit 2 means
bad usage or insufficient or contradictory evidence. The result gives the
verdict, fixed failure codes and `timing` comparing play through the later
export with the cold Exact reload. Keep the build identities and successful
exports separately. The reports cannot authenticate the binaries, prove
the chosen interval is in play or establish what the mark means.

The [rendered control](../../crates/pinch64-headless/tests/cartridge_run/route.rs)
checks every byte of each 32 KiB SRAM file. The guest increments the
first word after white. Erased SRAM becomes zero and shows green. Only
the cold boot carrying zero increments it to one and shows red.

#### Carry a Controller Pak

For a game that saves to a Controller Pak, add `--pak PORT` with the
card's port, 1 to 4. The carried bytes are then that card, and the steps,
names, verdict and exit codes stay the same. In the sequence above, make
these changes for port 1:

- Add `--controller-pak start.pak` to the play run and both replays. Use
  a disposable copy of the same starting card for all three. Start from
  a card that is already formatted and holds no note for this progress.
  The earlier boot then mounts a formatted card without the note, which
  is the case the mark has to tell from the saved one. From an
  unformatted start with one save between the actions, the earlier card
  is still unformatted, and a mark that any formatted card reaches would
  pass.
- Replace each `--save-out` with `--pak-out 1=before.pak` or
  `--pak-out 1=after.pak`.
- Replace each `--save` with `--controller-pak before.pak` or
  `--controller-pak after.pak`.
- Add `--pak 1` to the reader.

Ports 2 to 4 mount a card with `--port-controller-pak PORT=FILE`. See
[the export's limits](../../docs/TESTING.md#controller-pak-and-game-boy-files).

Every report must record a Controller Pak in that port, and both replays
must record it as `written`. Each cold boot must have mounted the bytes
its replay ended with. Only that port's starting bytes may differ between
the runs. Every other port must hold the same kind of accessory, from
the same starting bytes, in all five. The reader compares no other
setting of an accessory.

A cartridge save is other storage in this mode. The reader never carries
it. All five runs must start it from the same bytes, so the card is the
only difference between the two cold boots. This is the rule the cartridge
check already applies to each Pak. A game that needs both media to resume
misses its mark on the later boot and fails.

`erased` means the later card is all zero or all 0xFF. All zero is the
new card that the player mounts. Neither holds the ID block that a note
needs. The reader cannot recognize a formatted card without notes, since
each has its own serial. The mark must catch a card that was only
formatted.

A card has no `busy` flag and needs none. The machine stores each 32-byte
block whole when it runs the write command. The export reads that same
memory, so it holds every block written so far and no part of another. A
game's save takes many blocks, and the reader cannot tell that the last
one was written. As for SRAM, choose settled points and verify the game
has finished saving. If the play run continues well past the end action
and makes no later save, the later replay's card equal to the play run's
final card shows that the save was whole at that request.

A [second rendered control](../../crates/pinch64-headless/tests/cartridge_run/route.rs)
uses a cartridge with no save board and a card of 0xFF bytes in port 1.
The guest increments the card's first byte after white and clears the
rest of that block. The first write stores zero and shows green. Only the
cold boot carrying that card stores one and shows red. The control checks
every byte of both exports. The reader refuses the same reports without
`--pak` and with `--pak 2`.

### Count frame flips between actions

For [A3](../../docs/audits/2026-12-22-native-builds-proposal.md#5-phase-a--the-factory-test),
freeze the route, the two action names, the builds, the renderer
and the picture measure **before** the scored runs. Use the same Vulkan
device, driver and renderer revision. Record how each run excludes generated
and interpolated frames. The report alone cannot establish who drew a
picture. A fresh agent must review the pictures and recompute the count.

```sh
pinch64 cartridge run --fields 9000 --route play.route --render \
  --vi-memory 1 --format json IMAGE.z64 > "$work/play.json" &&
cargo xtask bench route frames --start begin --end finish "$work/play.json"
```

The reader takes one completed [route report](../../docs/TESTING.md#routes)
under the [same input limits](#compare-one-route-on-two-machines) as the
action comparer. Both actions must match after arming. Use the first picture
of each match, including for a hold. Seed with the start picture. For each
subsequent field through the end picture, compare with the **immediately
preceding field**, even after a repeat or an update in place.

| VI origin | RGB8 renderer scanout | Count |
|---|---|---|
| Changed | Changed | One flip and one frame |
| Changed | Same | One flip only |
| Same | Changed | One in-place change only |
| Same | Same | Neither |

The probe supplies VI registers. Picture equality uses the full scanout's
`rgb_sha256`. One changed pixel can count even if the route signature stays
the same. The reader needs native scale, stable progressive VI settings and
scanout size, and a fresh picture and valid probe on every field in the span.
It refuses interlace because a still can alternate between two fields.

The reader cannot tell motion from a still that the game draws again with
RDP noise dither. That noise differs from one draw to the next, so the
buffers hold different pixels and every such flip counts as a frame. Where
a span has to show motion, as an A3 scene does, check its pictures too.

Under VI gamma dither (`VI_CTRL` bit 2) a still gets different noise at
every scanout, so its digests never repeat and every flip would count as
a frame. The reader refuses such a report:

```text
VI gamma dither: record with --no-vi-gamma-dither
```

Record the run again with
[`--no-vi-gamma-dither`](../../docs/TESTING.md#scanout-and-rendering)
on every machine compared. The renderer then scans out as if the game left
that bit clear, the report says `"vi_gamma_dither": false`, and the reader
accepts the game. Equal scanouts remain the measure: two buffers count as
one picture only if the pixels the VI shows from them are equal, whatever
their unsampled bytes hold. The probe's `sha256` is never the picture. The
option changes pictures only, so the guest, its ticks and its flips are
those of a run without it. A wait or mark compares pictures within its
tolerance, so check that the actions still match at the same requests. A
report whose `vi_gamma_dither` is anything but `false` is refused as
invalid.

The reader also refuses ambiguous buffer shifts. Each distinct origin must
start a separate nominal image in RDRAM, aligned to a 16- or 32-bit pixel.
Use full VI strides through the last sampled row. For each axis, the extent
is one plus the integer part of `(offset + (positions - 1) * step) / 1024`
from the VI scale register. Use the active window in pixels horizontally
and in lines vertically, rounding a partial line up. Columns must fit the
stride, or end one sample past it, as a half-pixel step over an odd window
does. That sample is the next row's first pixel and, on the last row, one
pixel after the whole strides, which then belongs to the buffer.
The window must start on the visible canvas and span at least one
line. A start before the left or top edge can shift the source coordinates
when the renderer clips it. This tests separation, without tracing drawing
or filter reads.

On success the command exits 0 and prints one `pinch64-route-frames`
version 1 JSON object. The span rate is `frames * 93750000 / guest_ticks`,
including repeats and the final partial second. Use the integer counts and
ticks for comparisons. The histogram groups complete guest seconds from
the start match by frame count, including zero. Each second includes its
right edge. `mode` is the unique most frequent count, or `null` on a tie
or without a complete second. The tail has its own tick and frame counts.
`vi_gamma_dither` is `false` for a run recorded with
`--no-vi-gamma-dither` and `true` otherwise.
Choose the Exact steady interval separately from the span under test.
Exit 2 leaves the rate unmeasured. Keep the interval and the refusal.

The [rendered control](../../crates/pinch64-headless/tests/cartridge_run/route.rs)
sets gamma dither and samples half of each row. After black it shows four
buffers in turn: a picture, the same picture twice more, the second time
with other bytes in an unsampled column, and then a visible change. With
the option the reader counts three flips and one frame. Without it the
reader refuses, and no two of the stills have the same digest.

Retain raw reports, run inputs, picture evidence and commands privately.
Publish only authorized unnamed counts and ranges. An observed rate
supplies just one input to A3. Action order, audio, saves, independent
review and the remaining gate checks still apply.

### Check one cartridge against No-Intro

Use an authorized local image when a catalog entry is missing SHA-256 or
the header title is unclear. In a private terminal run

```sh
cargo xtask bench survey identify "$image"
```

The command reads the [pinned catalog](../site/README.md) and normalizes the
image to big-endian order as in a survey. Both check the supported byte
orders and 4 KiB to 252 MiB size range before normalization. Identification
does not validate boot code. It requires one SHA-1 or SHA-256
match, the same size and agreement with every supplied checksum, including
CRC32 and MD5. An unreadable or malformed image, no match, ambiguity or any
conflict exits nonzero without a report. It never launches a game, writes a
file or changes coverage.

Keep the JSON output private. `direct` confirms a supplied SHA-256.
`candidate` proposes an association where the DAT lacks SHA-256. Check
`image_sha256` against the specific revision in the public inventory.
Read `dump_status` independently. A `verified` mark describes the dump,
`unmarked` means the DAT omitted the status, and `baddump` is for
diagnostics only. Even a direct match can be a bad dump.
Review any proposed public association under the
[publication rule](../../docs/TESTING.md#compatibility-evidence-levels).
Bind it to the system, archive ID and DAT digest and recheck it on a source
change. Never publish a collection listing or treat a match as a new test.

### Survey a private collection

[`cargo xtask bench survey run`](../../crates/pinch64-bench/src/survey.rs)
writes one [inventory](../../docs/compatibility.json) record
per image without a person watching. Use it for retail cartridge images
the project owner holds, under the
[publication rule](../../docs/TESTING.md#compatibility-evidence-levels).
It needs a build with `rdp` and a Vulkan device. Each image cold boots with
an erased save. Port 1 rests, then presses Start and A in turn. If that
route fails, a second cold boot adds an empty formatted Controller Pak and
varied D-pad, stick and button presses.

A route passes on continued activity with sound. In the last sixth of the
run (at most 600 requests), the renderer must accept RDP draws in two
requests, or the scanout must show three different pictures on fields
without VI gamma dither. That dither adds fresh noise to every field, so
its scanout digests differ even on a frozen picture. A still interlaced
picture alternates between two scanouts. The second half must also
have non-zero audio. A guest halt, no picture, or a run of requests without a
field after input begins fails the route. That run is a thirtieth of the
requests, at most 120.

```sh
cargo xtask bench survey run --cache "$survey/records" --out "$survey/records.json" \
  --build "$(git rev-parse HEAD)" --host "$host" --renderer "$device" --timeout 900 \
  --expansion-pak --jobs 4 "$survey/pinch64" "$collection"/*.z64
cargo xtask bench survey merge --evidence "$issue_comment_url" \
  docs/compatibility.json "$survey/records.json"
```

Take `$device` from the same preflight as a rendered comparison. It is
appended to `$host` in each record. Use a stable executable copy built from
the named commit and unset `PINCH64_` variables. A shell without glob
expansion needs each image named. The default is 3,600 requests per route.
Run again with the same arguments after an interruption. A pass on either
route is reusable. A failure is reusable only if both routes failed
conclusively. Without a pass, any timeout or unusable report leaves the
image pending for retry. Use a fresh cache directory to repeat settled runs.
`--out` must be a new file.

The survey checks a version 1 boot refusal or a version 2 run against
the exit status. A run must match the image, input script, accessories,
erased save, renderer, memory size, exact timing and requested field sequence.
The survey uses the same segment and rate checks as route audio comparison.
Renderer failures, unknown stops, missing digests and incomplete audio
leave the route unsettled. A capture that lost samples cannot establish
sound or silence for this survey. The VI probe exception below still applies.

Checkpoints bind the raw image, setup, headless executable and compiled
benchmark tool, including its route and audio readers. Any change to one
of those binaries starts a new set of checks. The survey checks the image
again before caching. Checkpoints from the previous script are not reused.
An older exported summary alone cannot establish that its
inputs passed these checks. Before publishing
an affected observation, verify the matching original reports and exit
statuses independently or rerun the image. Keep old records intact.

Optionally add `--matches` to `run` to collect the same checked identities
as `identify` in the local report's `catalog_matches` list. This includes
reused cases. Unmatched images can still be surveyed. Ambiguous or
conflicting matches in this mode skip the affected image. Review any
candidate separately before proposing an association.

All surveys check the pinned DAT for known bad dumps before boot or
checkpoint reuse. They skip these inputs and return nonzero. The private
report retains normalized SHA-1s in `survey_sha1` for a second check
against the current DAT at merge. A known bad dump stops the merge before
any inventory write. Legacy reports without this field can only be checked
against DAT rows with a SHA-256. Recheck older inputs with `identify`
when in doubt. Keep the report local. Neither top-level field is imported
by `merge`.

A record holds the header title, revision, region, canonical big-endian
SHA-256, selected save board and outcome. It never holds a file name, path,
picture or sound. The same image in another byte order is one record. A pass
claims Boots only. It does not show that the picture is correct or that it
left a menu. A failure can be a silent screen the routes cannot leave, so
inspect it before treating it as a defect. An image refused at boot is a
failure. A timeout or unusable report is recorded without a level.
The headless command fails a run when a field's VI origin leaves RDRAM,
because it cannot digest those bytes. The survey reads only the VI
registers, so it accepts that failure when it is the only one reported. A file
that could not be surveyed exits nonzero.

Report the run on its owning issue first, then pass that comment to
`merge` as the evidence link of every added observation. `merge` adds
passed and failed records only. It matches an image by SHA-256 alone and
never changes an existing title or observation. A new entry is labelled a
privately held retail image. To join a curated or public entry, give that
entry its SHA-256 first. An observation ID covers one image, build and
memory size. Reimporting an identical observation adds nothing. If that
ID names different data or evidence, the merge stops before writing.
Check the conflicting records and give a distinct observation its own
stable ID before retrying. Review the diff, then build the [site](../site/README.md)
to validate the inventory.

## Fixed-work RDPQ comparison

Use the [fixed-work patch](rdpq-fixed-work.patch) to compare applications
on a common rendered workload. It keeps libdragon's seeded tile atlas and
sprite in one pose at 320×240 RGBA16. The guest completes 16 warmup draws
and 240 measured draws. At the end of each phase it reads a known pixel from
uncached guest RDRAM after the DP SyncFull interrupt. The expected RGBA5551
values are `07c1` for green and `f801` for red. These literal checks catch a
failure to render or to make the completed stamp visible to the guest.

Use a fresh libdragon checkout and an installed SDK built from
[`98154dafd5ac50e74ee09a5de1035d24a53f54f0`](https://github.com/n64brew/libdragon/tree/98154dafd5ac50e74ee09a5de1035d24a53f54f0).
From the libdragon checkout, with `pinch64` set to the absolute path of this
repository and `N64_INST` set to the SDK, run the existing example build.
[Pinned SDK build script](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/tools/build-toolchain.sh)

```sh
(
  set -eu
  test "$(git rev-parse HEAD)" = 98154dafd5ac50e74ee09a5de1035d24a53f54f0
  git apply --whitespace=error-all "$pinch64/tools/bench/rdpq-fixed-work.patch"
  make -C examples/rdpqdemo N64_INST="$N64_INST"
  sha256sum examples/rdpqdemo/rdpqdemo.z64
)
```

The measured ROM built with the pinned SDK and GCC 16.2.0 had SHA-256
`39f03e4236c5f1642205b3606989ad45d649c201239082b2cea4f14ecbefab20`.
The original RDPQ Demo retains its upstream authorship and terms. The
Pinch64 comparison additions are GPL-3.0-or-later. The checkout supplies
the upstream example and its assets. [Example source](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/examples/rdpqdemo/rdpqdemo.c) ·
[Upstream license](https://github.com/n64brew/libdragon/blob/98154dafd5ac50e74ee09a5de1035d24a53f54f0/LICENSE.md)

Build `pinch64` with the `rdp` feature and run it with a bounded request
budget and the exact DONE marker. Supply the same generated image and
8 MiB guest memory to each comparison participant.

```sh
pinch64 cartridge run examples/rdpqdemo/rdpqdemo.z64 \
  --render --expansion-pak --fields 400 --is-viewer --format json \
  --until-output 'P64 RDPQ DONE frames=240 sample=f801'
```

Require a completed run with no halt, zero `is_viewer.dropped`, and the
following exact ordered lines starting with `P64 RDPQ ` in `is_viewer.output`.
The retained upstream RDPQ debug instrumentation is part of the measured work
and can emit its own lines between the markers.

```text
P64 RDPQ BOOT
P64 RDPQ READY warmup=16 sample=07c1
P64 RDPQ DONE frames=240 sample=f801
```

For a negative control, change only the warmup call's expected pixel to
`0x07c0`. The ROM should emit `P64 RDPQ FAIL phase=warmup sample=07c1` before
READY. A FAIL or missing DONE leaves the timing sample unqualified.

Use a common monotonic clock and live marker capture to time READY to DONE.
Record each application's effective renderer, memory and pacing settings.
The headless command above returns the marker stream in its final report.
Its whole-process timing includes boot and report assembly. The guest draw
count describes the fixed work. Host presentation and endpoint latency
require their own observations. [Qualified paced comparison](https://github.com/boburning/pinch64/issues/40#issuecomment-7636699719) ·
[Headless renderer attribution](https://github.com/boburning/pinch64/issues/40#issuecomment-7637372559)

## Profile-guided builds on Windows

Use Rust host profile-guided optimization (PGO) to compare Windows x64 MSVC
release builds of the rendered headless executable. Open a dedicated x64 Visual
Studio Developer PowerShell in the checkout for all the blocks below. Close
that shell before returning to ordinary builds. Initialize the renderer
submodule and install `llvm-tools-preview` for the checkout's pinned Rust toolchain.
The explicit Cargo target keeps instrumentation out of host build scripts.
[Rust PGO workflow](https://doc.rust-lang.org/rustc/profile-guided-optimization.html)

```powershell
git submodule update --init third_party/parallel-rdp-standalone
rustup component add llvm-tools-preview

$target = 'x86_64-pc-windows-msvc'
$profdata = Join-Path (rustc --print sysroot) "lib\rustlib\$target\bin\llvm-profdata.exe"
$work = Join-Path (Resolve-Path .).Path ('target\pgo-' + [guid]::NewGuid().ToString('N'))
$raw = Join-Path $work 'raw'
[IO.Directory]::CreateDirectory($raw) | Out-Null
$env:RUSTFLAGS = $null
$env:LLVM_PROFILE_FILE = $null

function Build-PgoArm([string] $name, [string[]] $profileFlags = @()) {
    $env:CARGO_TARGET_DIR = Join-Path $work $name
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
    # Keep a nonempty encoded flag list so all arms use the same Cargo flag precedence.
    $flags = @('--cfg=pinch64_host_pgo_bench') + $profileFlags
    $env:CARGO_ENCODED_RUSTFLAGS = [string]::Join([char]31, $flags)
    cargo build --locked --release --target $target -p pinch64-headless --features rdp
    if ($LASTEXITCODE -ne 0) { throw "Build failed for $name" }
}

# Keep tool builds and their execution out of the training profile.
$env:CARGO_TARGET_DIR = Join-Path $work 'tools'
$env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
$env:CARGO_ENCODED_RUSTFLAGS = $null
cargo xtask roms (Join-Path $work 'roms')
if ($LASTEXITCODE -ne 0) { throw "Fixture generation failed" }
cargo build --locked -p pinch64-bench --target $target
if ($LASTEXITCODE -ne 0) { throw "Benchmark tool build failed" }
$bench = Join-Path $env:CARGO_TARGET_DIR "$target\debug\pinch64-bench.exe"

Build-PgoArm 'stock'
Build-PgoArm 'instrumented' @("-Cprofile-generate=$raw")
$env:CARGO_ENCODED_RUSTFLAGS = $null
$env:CARGO_TARGET_DIR = Join-Path $work 'tools'
$env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
$stock = Join-Path $work "stock\$target\release\pinch64.exe"
$instrumented = Join-Path $work "instrumented\$target\release\pinch64.exe"
foreach ($name in 'compute', 'mapped', 'tone', 'idle') {
    $env:LLVM_PROFILE_FILE = Join-Path $raw "$name-%m-%p.profraw"
    $rom = Join-Path $work "roms\$name.z64"
    & $bench run --runs 1 --fields 45 --arg=--memory --arg=0:4194304 $rom $stock $instrumented
    if ($LASTEXITCODE -ne 0) { throw "Training comparison failed for $name" }
}
```

The measured corpus also used `examples/rdpqdemo/rdpqdemo.z64` (52 requests)
and `examples/audioplayer/audioplayer.z64` (85 requests) from the same
[libdragon revision](https://github.com/n64brew/libdragon/commit/98154dafd5ac50e74ee09a5de1035d24a53f54f0).
Compare stock and instrumented with `--arg=--render` and give each image its own
`LLVM_PROFILE_FILE` pattern in the same directory. For Audio Player also pass
`--arg=--input` and the path to this input script as a second `--arg`. The
Audio Player run captured 42,014 PCM frames. [Fixture hashes and measurement record](https://github.com/boburning/pinch64/issues/10#issuecomment-7631067026)

```text
0 0x0000 0 0
10 0x1000 0 0
16 0x0000 0 0
25 0x8000 0 0
35 0x0000 0 0
50 0x8000 0 0
55 0x0000 0 0
end 160
```

```powershell
$env:LLVM_PROFILE_FILE = $null
$merged = Join-Path $work 'merged.profdata'
& $profdata merge -o $merged $raw
if ($LASTEXITCODE -ne 0) { throw 'Profile merge failed' }
& $profdata show --all-functions --counts $merged |
    Select-String -Pattern 'Machine3run|VectorUnit7execute' -Context 0,3
Build-PgoArm 'optimized' @("-Cprofile-use=$merged", '-Cllvm-args=-pgo-warn-missing-function')
$env:CARGO_ENCODED_RUSTFLAGS = $null
$env:CARGO_TARGET_DIR = Join-Path $work 'tools'
$env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
$optimized = Join-Path $work "optimized\$target\release\pinch64.exe"
Get-FileHash -Algorithm SHA256 $stock, $optimized, $merged
```

Keep raw and merged profiles local. Time the stock and profile-use executables
on inputs held out from training. Use the same uninstrumented
`& $bench run --fields 60 --arg=--render
--arg=--memory --arg=0:4194304` with `examples/rspqdemo/rspqdemo.z64` from the
same libdragon revision and the two executables. The training and holdout demo
ROMs both have the header title `RSPQ Demo`. Match their paths and hashes
before comparing. Record the profile and executable digests, workload,
renderer, first-use cost and memory observations. Check the optimized executable
with the training files absent. SDL needs its own measurements. Any later
standalone promotion needs measurements on the delivered Slint package under
#10, #11 and #370. Keep [earlier Qt measurements](#earlier-qt-measurements)
with their original conditions.

### Windows SDL profile training and holdout

In a fresh shell and isolated benchmark checkout, apply the
[startup and exit observation patch](sdl-pgo-observations.patch) before
building any arms. Use the same patched runtime source for every arm.

```powershell
git apply --whitespace=error-all tools/bench/sdl-pgo-observations.patch
if ($LASTEXITCODE -ne 0) { throw 'SDL observation patch did not apply' }
$env:PINCH64_SDL_HOST_PROOF = '1'
```

Reuse the setup through the `Build-PgoArm` definition in a fresh work
directory. Change its Cargo package to `pinch64-desktop`, keep
`--features rdp` and the explicit MSVC target, and use
`pinch64-desktop.exe` in each arm's release directory. Build the stock and
instrumented arms with the same flags as above. The SDL build uses profiles
collected on its own cartridge path.

Stage copies of the same six public training inputs and use the request
counts above. Use the original libdragon examples from the pinned revision.
Pass `--input $audioInput` only for Audio Player, with `$audioInput` pointing
to the script above. From a separate output directory for each run, launch
the selected executable with `--cartridge --scale 1 --frames $requests $rom`.
Use absolute executable, ROM, input and profile paths. Keep normal pacing
and the same effective GPU, RDRAM mode, SDL presentation and audio drivers
in every arm. The measured host used `SDL_VIDEO_DRIVER=windows` and
`SDL_AUDIO_DRIVER=wasapi` with the host Block and Tile overrides unset.

For every accepted launch, require a successful process exit,
`p64-sdl-exit requests=$requests reason=frames`, and matching effective
configuration in the `p64-sdl-window` and `p64-sdl-rdp` startup lines.
Reject any guest halt or renderer or audio fallback, including during
lean profile generation and timing.

For a correctness pair on each input, add `--trace fields.trace
--audio-dump guest.pcm --screenshot final.bmp` to both the stock and
instrumented launches. Require exactly the requested number of trace rows
and byte equality for all three artifacts. Direct profiles from these
instrumented proof runs to a separate directory outside `$raw`. For each
input, run the instrumented executable again at the same request limit
with the capture flags omitted, and use a distinct `LLVM_PROFILE_FILE`
pattern under `$raw` as above. Use the existing merge step with only those
lean profiles. Check for live counts in `Machine::run`, the SDL cartridge
entry, and `Sound::play` before building the profile-use arm.

With the staged training inputs and profiles absent from their original
paths and `LLVM_PROFILE_FILE` unset, repeat the stock and profile-use
correctness pair on `examples/rspqdemo/rspqdemo.z64` from the same libdragon revision
(SHA-256 `b8d8bc04465fcc1abcfdc2806928a4e0eb22e1507d1fade62e0fe798812dfe53`).
Use `--cartridge --scale 1 --frames 60 $rom` with the same capture flags.
In separate timing runs, use that 60-request invocation plus
`--no-pacing`, with the capture flags omitted. Measure whole-process time
with a monotonic clock. Include repeated stock/stock pairs and alternate
the launch order of stock/profile-use pairs.

The original SDL qualification on the Radeon RX 9070 XT used
imported 4 MiB RDRAM, a 320×240 Direct3D 11 window and WASAPI. The 60-request
holdout traces and final images matched exactly. Both holdout PCM dumps
were empty. Median paired savings were 0.291 s stock-first and 0.311 s
profile-use-first, with a maximum absolute stock/stock difference of
0.021 s. These measurements cover unpaced public RSPQ whole-process time.
Paced retail audio and presentation remain separate qualification.
[Native SDL measurement and executable hashes](https://github.com/boburning/pinch64/issues/10#issuecomment-7638695294)

### Earlier Qt measurements

For reproduction, use the source and tools at the measured revision.
Instructions preserved at a pre-cutover revision cover
[paired Qt sessions](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/tools/bench/README.md#compare-paced-qt-sessions),
[Windows profile training and holdout](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/tools/bench/README.md#windows-qt-player-profile-training-and-holdout)
and [Linux profile-guided builds](https://github.com/boburning/pinch64/blob/99d88dce01208e87186348cb3e2c3f48485e5635/tools/bench/README.md#profile-guided-qt-builds-on-linux).
Keep the original host, toolkit, feature and training scope with each
result. Older reports can omit `trimmed_frames` and `repeated_frames`. A
difference requires the counter in both reports.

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

On Linux, macOS and Windows,
[samply](https://github.com/mstange/samply) records a sampled profile of
every thread without system packages. Pinch64 writes no perf map or
jitdump, so samples in generated code show as unnamed addresses. It is a
developer tool, not a dependency of any crate. Cargo development
dependencies cannot install binaries, so each contributor installs the
pinned version into their own Cargo bin directory:

```sh
cargo install --locked samply@0.13.1
samply record --save-only -o /tmp/bench/compute.json.gz -- \
  target/release/pinch64 cartridge run --fields 60 /tmp/bench/compute.z64
samply load /tmp/bench/compute.json.gz
```

On Windows samply records through ETW, which may ask for administrator
rights. On Linux a non-root user needs `kernel.perf_event_paranoid` of 1 or lower,
for example `echo 1 | sudo tee /proc/sys/kernel/perf_event_paranoid` until the
next boot. Keep profiles of retail cartridges on the machine that ran them.
They hold guest code addresses and timings for that title.

## Private test inputs

For authorized Linux development sessions only, set `PINCH64_LIBRARY_HOST`
to the approved hostname without a scheme or path. Restrict the environment's
HTTPS secrets to that exact host. Codex supplies `PINCH64_CF_CLIENT_ID` and
`PINCH64_CF_CLIENT_SECRET` through network secret substitution. Claude injects
both Cloudflare Access headers in the proxy, so leave those variables unset.
Never put raw credentials in a command, Git or a log. Use trusted checkouts only.

Use a maintained [curl](https://curl.se/docs/manpage.html) on PATH for
online requests. Private-library commands pass the HTTPS URL and any
Access headers to curl over stdin, ignore curl startup files and reject
redirects and partial responses. Offline use needs no curl or credentials.
Start with a non-game file. The helper prints the prepared local path.

```sh
cargo xtask bench private-library get pinch64-testing/health.txt
cargo xtask bench private-library list 'roms/n64/'
cargo xtask bench private-library get 'EXACT RELATIVE CATALOG PATH'
cargo xtask bench private-library --offline get 'EXACT RELATIVE CATALOG PATH'
```

Online commands refresh the private `pinch64-testing/catalog.json` mapping
of relative file paths to lowercase SHA-256 digests. The library owner must
refresh the catalog when files change. This checks transfer and cache integrity
against the authenticated origin. It cannot independently establish provenance.
Use a trusted library and keep listings, paths, hashes, saves and runs private.
For reproducible runs record the revision and input digest in private evidence.

The owner-only `~/.cache/pinch64/private-library` holds the catalog, verified
sources and regenerated working files. Delete it to clear private inputs before
sharing a runner or image. Copy writable test data into an isolated session
before use. Fetching again replaces the working file. Offline mode uses the
last catalog and rechecks cached sources. Remove a corrupt source and retry
online. Inputs and decoded outputs are each limited to 128 MiB. Use raw files
or single-file ZIP or 7z archives. Rust reads stored and Deflate ZIP
members. For 7z or BZIP2/LZMA ZIP members, install a maintained `7zz`
or `7z` on PATH. The helper reads the payload from stdout and never
uses archive member paths as destinations or launches the emulator.
Public tests use synthetic inputs and require no network or private library.
