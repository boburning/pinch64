# nemu64-test baseline

[nemu64-test](https://github.com/thelemmy/nemu64-test) (n64-systemtest) is a
hardware test ROM for the CPU, COP0/COP1, TLB, caches, RSP, RDP and the
memory-mapped interfaces. Pinch64 runs the whole ROM as one headless session,
with one level and one engine per record. Every test
the ROM starts or skips in a completed walk has its own entry, in ROM order.
Use the unmodified source for normal runs and the [diagnostic hook](#diagnose-a-guest-stop)
to continue past a guest stop.

## What is tracked

| File | Contents |
| --- | --- |
| [`baseline.json`](baseline.json) | Base Reference run in `pinch64-nemu64-baseline` v2, with input identity, final-round observations, ROM summary and `tests[]` in ROM order. |
| [`baseline-fast.json`](baseline-fast.json) | Base Fast run in the same format. |
| [`baseline-timing.json`](baseline-timing.json) | Timing only, Reference. |
| [`baseline-cycle.json`](baseline-cycle.json) | Cycle only, Reference. |
| [`cargo xtask conformance walk`](../../crates/pinch64-conformance/src/walk) | The host-side runner. Cargo builds it independently of the emulator and the renderer. |
| [`skip.patch`](skip.patch) | Optional progress and filtering hook for diagnosing guest stops. |

The ROM is not committed. Each `tests[]` entry has a `name` and a `status`.
Some names belong to more than one test, so a repeated name also carries
`occurrence` (2 for the second test with that name).

- `pass`: the test ran and reported no failure.
- `fail`: the test ran and reported a failure. `failures[]` lists the input and the ROM's message for each failure, including any continuation lines, and `kind` when the failure was an exception.
- `blocked` (diagnostic walk only): a guest stop or exhausted field budget was attributed to this name. `stop` gives the reason and, for a halt, the guest PC. A skip says nothing about the test's expectations. When two tests share a name, both are skipped and both carry the stop, although only one of them caused it.

The ROM's summary counts its own checks (parameterized inputs count
separately). It does not count blocked tests, because they were skipped. The
walk stops with an error if its failure count disagrees with that summary,
if a failure report does not name the running test, or if a stop comes after
a skipped test instead of inside a running one.

## Reproduce

From the Pinch64 root, check the parser, identity, round handling and host
deadlines with authored fixtures. This check needs Git and the workspace
toolchain. Building the guest is separate.

```sh
cargo test --locked -p pinch64-conformance
```

Clone nemu64-test outside the Pinch64 Cargo workspace. In the pinned guest
checkout, `rustup toolchain install --no-self-update` reads its own
`rust-toolchain.toml` and installs the guest nightly and `rust-src`. The walk
uses `rustup run` with that channel and the guest checkout's `target`
directory, even under a host toolchain override. Put `nust64` 0.4.1 on `PATH` (`cargo +stable install nust64
--version 0.4.1 --locked`). You also need a Vulkan device such as lavapipe
and the [renderer build inputs](../../docs/DEVELOPMENT.md#parallel-rdp-fixtures).
Start with the unmodified pin. The runner builds the ROM and runs it once per walk
with the Expansion Pak (the ROM assumes an 8 MiB heap), IS-Viewer 64 text
output and paraLLEl-RDP.

```sh
git clone https://github.com/thelemmy/nemu64-test /tmp/nemu64-test
git -C /tmp/nemu64-test checkout 7c07e811515105a83688a9f2c602681a8bdd17fe
(cd /tmp/nemu64-test && rustup toolchain install --no-self-update)
cargo build --locked --release -p pinch64-headless --features rdp,native-rsp,compiled-cpu
cargo xtask conformance walk /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-reference \
    --engine reference --pinch64-source "$(git rev-parse HEAD)"
cargo xtask conformance walk /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-fast \
    --engine fast --pinch64-source "$(git rev-parse HEAD)"
```

The pinned [Cargo features](https://github.com/thelemmy/nemu64-test/blob/7c07e811515105a83688a9f2c602681a8bdd17fe/Cargo.toml#L6-L25)
default to Base. Omitting `--level` keeps that build. For separate Exact
walks use the same pinned checkout and executable, one walk at a time
(the guest builds share an output path).

```sh
for level in timing cycle; do
    cargo xtask conformance walk /tmp/nemu64-test target/release/pinch64 "/tmp/nemu64-$level" \
        --level "$level" --engine reference --pinch64-source "$(git rev-parse HEAD)"
done
```

These builds use `--no-default-features --features timing` or
`--no-default-features --features cycle`. Adding a feature alone also runs
Base. New walks bind `identity.options.level` to the build and reject
a missing, different or additional summary category. Compare records only
within a level. The historical Timing and Cycle records use `2084333`. Start fresh for a different level.

Omitting `--engine` selects `reference` (Exact). Only `fast` passes `--fast`
to the headless executable. Check `identity.options.engine` before comparing
the ordered `tests` arrays. Match by position, name and occurrence and inspect
the full failure details. Compare the ROM digest and pin across the two runs.
The v2 input identity and the guest-time summary are separate observations, not values to
copy from the historical run. Use the actual staged
executable, not a forwarding script whose digest cannot identify its target.
Bare executable names refer to files in the current directory, not `PATH`.
Supply the commit only for a binary built from that revision.

The ordinary Fast walk leaves CPU compilation off. For a player-path
comparison, repeat both runs on the same built Base ROM before changing
levels. Require native RSP calls and check Fast CPU instructions in the
reports. Compare each IS-Viewer output and field sequence with its walk.

```sh
rom=/tmp/nemu64-test/target/mips-nintendo64-none/release/n64-systemtest.z64
for engine in reference fast; do
    set --
    if [ "$engine" = fast ]; then set -- --fast --compile-cpu on; fi
    PINCH64_NATIVE_RSP=1 target/release/pinch64 cartridge run "$rom" \
        --fields 6000 --expansion-pak --is-viewer --until-output "Finished in" \
        --render --require-rsp-segment --format json "$@" >"/tmp/native-$engine.json"
done
```

### Diagnose a guest stop

Without the hook a missing summary ends the run with an error, the last
report and text, no attributed skip and no new baseline. The pinned
[runner](https://github.com/thelemmy/nemu64-test/blob/7c07e811515105a83688a9f2c602681a8bdd17fe/src/tests/mod.rs#L717-L720)
sends each progress line in three pieces. Its [IS-Viewer writer](https://github.com/thelemmy/nemu64-test/blob/7c07e811515105a83688a9f2c602681a8bdd17fe/src/isviewer.rs#L44-L50)
waits **before** the length store. The last piece can still be in flight at
a stop, so the last complete line may describe an earlier test.

First check the halt or increase an insufficient field budget in a fresh
directory. To walk past a reproducible blocker, use a separate patched
checkout and output directory. Keep the original report for comparison.

```sh
git -C /tmp/nemu64-test worktree add --detach /tmp/nemu64-diagnostic 7c07e811515105a83688a9f2c602681a8bdd17fe
git -C /tmp/nemu64-diagnostic apply "$PWD/conformance/nemu64-test/skip.patch"
cargo xtask conformance walk /tmp/nemu64-diagnostic target/release/pinch64 /tmp/nemu64-stops \
    --pinch64-source "$(git rev-parse HEAD)"
```

The hook waits for PI idle after `Running NAME...` and before entering the
test. Only this walk records attributed stops in `skips.json` and rebuilds
with those names in `NEMU64_SKIP_TESTS`. Each listed test prints
`Skipping NAME...` instead of running. A partial line, a stop before any
test or a stop after a skip cannot be charged to a previous test. A field
budget alone does not prove an unsupported operation. Synchronization
changes guest timing and skipped tests omit their side effects. Compare
ordered results and keep the two runs' evidence separate.

### Outputs and resume

Use a fresh output directory outside the ROM source checkout for each walk.
Existing walk outputs are refused unless `--resume` is explicit; a failed
fresh run cannot leave an older baseline looking like its result. Each readable report updates
`output.txt` with the ROM's IS-Viewer text before checking the outcome.
A failed rebuild or host timeout leaves that last report available.
`report.json` retains the last validated production report, including the
exact ROM digest and any actual execution counters. The runner rejects
duplicate JSON members and checks the ROM hash before and after execution
against `cartridge_sha256`. Its scope is
that round. `skips.json` records the run identity even for an empty skip set.
Running a test already in the skip set ends the walk with a
no-progress error. Build failures, malformed reports, renderer errors and
host timeouts do not add guest skips. Only a completed walk produces a
new baseline.

Each locked Cargo build has a 600-second host deadline and each Pinch64
invocation has 300 seconds. Set `--build-timeout` and `--run-timeout` in
positive whole seconds for the host in use. The independent `--fields`
budget is in guest execution requests. On timeout the walker reports the
phase and the last 2 KiB of each captured stream. On POSIX it terminates
the new process group. Windows requests tree termination with taskkill
and falls back to stopping the leader. Windows cleanup and detached
descendants remain unqualified.

`--resume` starts from a versioned `skips.json`, so an interrupted walk can
continue, and a finished one can be parsed again in one round. The record binds
skips to executable content, the pinned revision and actual tracked/nonignored
ROM source files, hook state, the built walker's SHA-256, guest level/field/render/engine
options, host OS/architecture/release and hashed compiler/renderer overrides.
When `src/tests/mod.rs` matches the pinned Git blob, `skip_patch_sha256` is
`null` and nonempty skip records are refused. For a changed runner the
walker checks that the patch applies in reverse and records the patch's
SHA-256. Other source edits are
fingerprinted without certifying their expectations. Ignored build output
is excluded. Use a clean, unmodified pin for ordinary baseline refreshes.

A changed engine, binary, source, applied patch, relevant override or option refuses resume
before executing the ROM or changing existing output. Inputs are checked again
around each round before publishing skips or a baseline. Host deadlines may
change because host timeouts never become guest skips.

`walk inputs changed` names the changed identity fields from `skips.json`
without printing their values. For example, a parallel Cargo
test can replace the walker in `target/debug` with a different build of
the same source. This changes `walker_sha256` even when the emulator and
guest are unchanged. Finish the build before starting a fresh walk, or use
separate Cargo output directories for concurrent builds.

Legacy bare skip maps and runs from earlier walker implementations have
incompatible identities. Preserve those records and start a fresh directory.
Do not copy their skips into a new run. The diagnostic build receives the
skip names in sorted order on every round. Resume records are replaced
atomically so an interrupted write cannot truncate the previous record.

The walker checks each round against the headless report before publishing
a report, skip decision or baseline. Reference requires Exact throughout.
Fast requires the Fast request and engine marker, an Exact boot and a switch
to the requested profile during the run. New records retain the report's
`timing` in `observed`.

New baseline v2 records contain `identity` and `observed`. Executable SHA-256
identifies the staged build. `--pinch64-source FULL_COMMIT` may associate the
source used to build that copy; it is labeled **caller-supplied**, never inferred
from the working checkout or filename. Without it source is explicitly
unavailable. `observed` copies final-round version, host, renderer, native
execution counters and ROM digest from the production report. A missing field
is `null`, not zero; reference runs currently omit native counters. Requested
native execution does not establish substantial generated coverage. The full
last-round report remains available for inspection.

These fingerprints prevent accidental mixing of the recorded inputs. They are
not a hermetic-build attestation: keep the documented toolchain, dependencies,
external Cargo configuration, Vulkan driver and any other unreported inputs
fixed. A driver or build-tool change needs a fresh walk. Hashes of selected
override values avoid publishing local paths; credentials are not collected.

Each baseline is a dated record for the Pinch64 source commit named under
[Current result](#current-result). When a change
moves a test out of `blocked` or `fail`, refresh the affected engine’s record in the same
PR and say why in the PR description. A test moving the other way is a
regression. Changes that merged before this baseline existed are picked up by
the next refresh.

### Explain an unsupported instruction

Each skip set can change the linked layout. Looking up an earlier PC in
the last build can silently name a different function. For an optional
offline annotation, supply a trusted `llvm-readobj` executable. For example,
on Linux with Rust's `llvm-tools` component installed, use a fresh walk.

```sh
reader="$(rustc --print target-libdir)/../bin/llvm-readobj"
"$reader" --version
cargo xtask conformance walk /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-explained \
    --explain-stops "$reader"
```

At an unpatched stop or after recording a blocked test the walker looks for a CPU
`unsupported_instruction` with a PC and word. It checks the round's ROM
SHA-256 against the run report and passes the first aligned embedded ELF to
LLVM. This covers the pinned uncompressed big-endian MIPS ELF64 layout,
with matching entry point, direct KSEG0 mapping into the 8 MiB RAM window,
a single covering load and a sized function in file-backed executable
code. The four bytes at the mapped ROM offset must match the observed
instruction. A missing reader, a reader failure or timeout (15 seconds),
ambiguous symbols or an unsupported layout can leave the stop unexplained.

The console gives a **static candidate**, its byte displacement, the byte
offset in the ROM and that round's digest. A single word can coincide
after a patch, copy or overlay. This cannot establish the live function's
identity, its lifetime or whether it can be replaced. Report the reader
version with any saved annotation. The option and reader are independent
of skip identity, test attribution and the baseline. Resuming skips
earlier rounds and therefore omits their annotations.

## Current result

### Timing and Cycle on Reference

Pinch64 `61f71608a14bf22e14cc8484b8f9a0b2af858d48` ran the unmodified
`2084333` on Linux x86-64 with lavapipe, Expansion Pak and Exact v1 throughout.
Both walks finished in one round without skips. Positions below are
one-based within each record.

| Level | Requests | Entries passed | Checks failed | Blocked |
| --- | ---: | ---: | ---: | ---: |
| [Timing](baseline-timing.json) | 538 | 26 of 27 | 9 of 1,630 | 0 |
| [Cycle](baseline-cycle.json) | 8 | 8 of 8 | 0 of 9 | 0 |

**All nine failures are Timing entry 22, an uncached RDRAM load with VI
disabled.** The ROM tries each MiB boundary from `a0000000` through
`a0700000` and repeats the last. Every input passed range and median,
then reported a mean of 32.0 CPU clocks, 2.07 below the non-PAL target
and 1.07 below its lower limit. No other group failed.

This is a documented approximation. [Memory stall costs](../../docs/ARCHITECTURE.md#memory-stall-costs)
and [uncached transfers](../../docs/ARCHITECTURE.md#uncached-rdram-transfers)
give an idle LW without a row change [31 stall clocks](../../crates/pinch64-core/src/cpu_stall.rs#L134-L143)
plus issue. Repeating the same address with no consumer fits the
32-clock median. [RDRAM and RI](../../docs/ARCHITECTURE.md#rdram-and-ri)
explicitly omits refresh delays. Missing occasional longer service
could raise the hardware mean, but this test cannot identify its cause.
Neither that scope limit nor D34 approves changing the profile. Adding
two clocks to every load would miss the median. See the
[single-address reproduction](https://github.com/boburning/pinch64/issues/4#issuecomment-8241220808).

| Other coverage | Outcome and limit |
| --- | --- |
| Timing 1–10, 12–13, 15–17 | COP0 counters and Compare, Count calibration, CPU and COP1 operation costs, exceptions, dependencies and branch annulment passed. |
| Timing 11, 14, 18–21, 23 | Warm accesses, buffered stores, cache size, conflict misses with VI on and off, VI-on uncached loads and CACHE operations passed. No separate VI scanout failure. |
| Timing 24–27 | The first three “RSP Timing” probes check the RDP clock ratio, writes and width. The last measures RSP SLL. All passed. |
| Cycle 1–6 | [Overlapping stores and instruction fills](../../docs/ARCHITECTURE.md#translation-caches-and-reservations) and invalidation returned the expected old or new instructions. These checks do not establish the physical fill cycle. |
| Cycle 7–8 | After [faulting CTC1](../../docs/ARCHITECTURE.md#coprocessor-execution), Cause.CE matched the following MFC1 or MFC2 (1 or 2). This covers those two sequences only. |

#### Where the expectations come from

[Upstream #27](https://github.com/thelemmy/nemu64-test/pull/27)
reports stable Timing runs on NTSC and PAL consoles. It explicitly
describes tuning RAM expectations on hardware, including the VI-off
uncached read. The [four memory tests](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/timing/cache.rs#L164-L420)
check range, then median (±1), then average. These are acceptance windows
around measurements. A first failure leaves later statistics unknown.

| LW probe | Median in CPU clocks | Mean and tolerance in CPU clocks |
| --- | ---: | --- |
| Conflict miss, VI off | 41 | 42.5 ± 0.5, PAL 44.05 ± 1 |
| Conflict miss, VI on | 42 | 43.25 ± 1.1 |
| Uncached, VI off | 32 | 34.07 ± 1, PAL 35.06 ± 3 |
| Uncached, VI on, same / other 1 MiB bank as display | 36 / 32 | 36.3 / 32.5, both ± 4 |

The [HI/LO interlock table](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/timing/mod.rs#L700-L739)
labels 5/8/37/69 clocks for MULT/DMULT/DIV/DDIV including unsigned
variants as measured. It adds the intervening NOPs and one for MFLO.
[NEC Table 3-12 and the implementation contract](../../docs/ARCHITECTURE.md#multiply-divide-and-cop1-arithmetic)
provide a separate cross-check. The [clock comparison](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/rsp_timing/mod.rs#L100-L168)
derives its target from elapsed Count ticks × 4/3 with a tolerance of
20 RDP clocks. Its target changes with the run.

The console report does not supply raw captures for each instruction,
COP0 counter, dependency, cache operation or RSP test. It also predates
[changes to JAL placement](https://github.com/thelemmy/nemu64-test/pull/31)
and [exception cases](https://github.com/thelemmy/nemu64-test/pull/28).
[Cycle](https://github.com/thelemmy/nemu64-test/commit/09a9f77532b13c827a854a00c0c407a3a743e764)
documents hardware behavior through visible instruction bytes and exception
state. I found no per-case console log for this pin. Treat the remaining
constants and outcomes as suite expectations. A Pinch64 pass or failure
cannot establish a console value.

### Fast and Reference on the same build

On Linux x86-64 with lavapipe, Pinch64
`457089f189e41cf5d539d141c49d020eae669136` ran the unmodified
`7c07e811` Base ROM with an Expansion Pak. The two records agree on
ROM digest and all 1,120 names in order. Neither walk skipped a test.

| Engine | Requests | Entries passed | Failed checks out of 4,773 |
| --- | ---: | ---: | ---: |
| Reference (Exact v1) | 667 | 1,120 | 0 |
| Fast v7 | 653 | 1,041 | 162 |

Fast switched from Exact at tick 5,957,528 in request 0. The separate
native runs above made 604,103 and 389,854 RSP segment calls respectively.
Fast executed 242,244,411 compiled CPU instructions. Each engine reproduced
its walk's IS-Viewer output and fields. These counts describe one run.

Compared with [the previous records](https://github.com/boburning/pinch64/tree/457089f189e41cf5d539d141c49d020eae669136/conformance/nemu64-test),
upstream dropped duplicate software interrupt and VRSQL registrations,
disambiguated names and added 33 signed DIV cases at entry 394.
Those expectations derive from Accu64's revision 2.2 model. Entries
998–1,001 now check all four reciprocal high outputs instead of storing
one twice and missing the last. Both engines pass those entries. No
new per-case console capture is implied. The same 79 Fast tests fail.
Seven failure reports differ in cache tag values.

#### All 79 differing entries

Numbers are **one-based positions** in either `tests` array. Each row groups
the first failed expectations by mechanism. The record retains each input
and message. See the [Fast contract](../../docs/ARCHITECTURE.md#fast-engine)
and its [cache and FPU rules](../../crates/pinch64-core/src/reference/fast.rs).
Fast keeps line records for timing and SP DMA, while the CPU sees coherent
memory. Those records cannot supply separate stale bytes or arbitrary tags.

| Positions | Why the ROM fails on Fast |
| --- | --- |
| 412–426, 513–514, 518 | Cached and uncached aliases see stores immediately. The ROM expects stale bytes or RAM unchanged until writeback, including both occurrences of the index writeback test. |
| 427–431, 438, 457, 505–507, 515–516 | Index Load Tag reconstructs TagLo from a present line or returns zero. Dropping a line loses its physical tag. Index Store Tag drops the line even when the ROM installs a valid tag. The data record reports a held line as dirty. |
| 432, 434–435, 437, 440–443 | Create Dirty Exclusive, manual tag changes and invalidation cannot retain, move or redirect dirty bytes independently of RAM. |
| 444–446, 454–456, 509 | Modified instructions are visible before the expected invalidation or fill, including a write within a block. |
| 458, 511 | Instruction hit writeback has no older instruction bytes to copy back over RAM. |
| 545–549, 551–552, 559–564 | All 96 parameter failures compare FCSR. The only missing fields are the Inexact flag and cause, which burst arithmetic omits. |
| 581–592 | The randomized hashes include FCSR as well as the result. See the diagnostic below. |
| 749, 751, 756–759 | The cached stores already reached RAM before MI Repeat was armed. No subsequent dirty writeback reaches MI to consume Repeat on eviction or a CACHE operation, so bit 7 stays set across the count and wrap cases. |
| 763 | The [failed SC probe](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/mi/repeat.rs#L2296-L2311) passes its SC status and armed Repeat checks. Its earlier cached store already exposed byte `0x11` over sentinel `0x5a`. |

On the earlier `2084333` pin, a separate diagnostic isolated the 12 hashes by changing only
[the FCSR hash input](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/cop1/randomized.rs#L63-L64)
to `(result_fcsr.raw_value() & !0x1004) as u64`, masking bits 2 and 12.
Both engines ran that ROM (SHA-256
`9eec500cf5a0cd3335327beded4bf6122b38c144bc03f3455827dc423e25c83e`).
All 12 observed hashes then agreed with each other. Both engines failed
the original unmasked expectations, as expected. Hash agreement cannot
prove equality of individual results. Neither diagnostic run supplies a
baseline.

### Historical Reference run

The earlier Reference walk ran the unmodified `2084333` ROM on `main` at
`20d3cd8daa4e8a21c905bf235d7346dd4ea7f1a7`, on Linux x86_64 with lavapipe
and the reference engine. The record is v2 and carries the run identity.

- All 1,121 entries pass, none fail and none are blocked. Seven names appear twice.
- The ROM reports `Failed 0 of 4742 tests`.
- A second walk with the compiled CPU path, since removed, gave the same ordered `tests` array.

The move from `9a8b9f7` added 81 entries and removed none. The new tests
found faults in jumps and `ERET` in delay slots
([#2199](https://github.com/boburning/pinch64/issues/2199)), 32-bit
addresses with stray upper bits
([#2203](https://github.com/boburning/pinch64/issues/2203)) and MI Repeat
([#2205](https://github.com/boburning/pinch64/issues/2205)), all fixed at
this commit. The
[original VR4300 probes](../vr4300-delay-slot/README.md) can still capture
an untaken `BEQ` or `BGEZAL` in a `J` delay slot on a console.

## Provenance and license

nemu64-test is MIT-licensed (Copyright (c) 2021 lemmy-64). `skip.patch`
modifies that source and is offered under the same MIT terms.
[#38](https://github.com/boburning/pinch64/issues/38) owns this runner and
the diagnostic hook. Retire the corresponding part when upstream supplies
reliable progress synchronization or per-test filtering. Verify a forced
early stop and the ordered results after recovery before removing either.
The [Rust walker](../../crates/pinch64-conformance/src/walk) is original
Pinch64 code (GPL-3.0-or-later).
The records hold test names and
failure messages that the ROM printed. Their expectations come from nemu64-test, not from Pinch64.

[n64-systemtest](https://github.com/lemmy-64/n64-systemtest/blob/196f5421173220eb2f63a7a99c64795dc0ea0698/README.md)
directs users to nemu64-test. The two histories share
[65abf15](https://github.com/thelemmy/nemu64-test/commit/65abf1591637174554495517242ca7ff29181955).
The [pinned revision](https://github.com/thelemmy/nemu64-test/commit/7c07e811515105a83688a9f2c602681a8bdd17fe)
includes later work such as the [COP0 move timings](https://github.com/thelemmy/nemu64-test/blob/69a7a1415ccdb607f1b58b1cd73f1b44bf608c57/src/tests/timing/mod.rs#L403-L423).
The original suite was developed against hardware. Console verification of
individual additions remains unconfirmed. Investigate failures against
independent evidence before changing guest behavior.
