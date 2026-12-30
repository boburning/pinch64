# nemu64-test baseline

[nemu64-test](https://github.com/thelemmy/nemu64-test) (n64-systemtest) is a
hardware test ROM for the CPU, COP0/COP1, TLB, caches, RSP, RDP and the
memory-mapped interfaces. Pinch64 runs the whole ROM as one headless session,
and [`baseline.json`](baseline.json) records the per-test result. Every test
the ROM starts or skips in a completed walk has its own entry, in ROM order.
Use the unmodified source for normal runs and the [diagnostic hook](#diagnose-a-guest-stop)
to continue past a guest stop.

## What is tracked

| File | Contents |
| --- | --- |
| [`baseline.json`](baseline.json) | `pinch64-nemu64-baseline` v2: the input identity, final-round observations, ROM summary and `tests[]` in ROM order. |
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
Start with the unmodified pin. The runner builds the ROM and runs it once
with the Expansion Pak (the ROM assumes an 8 MiB heap), IS-Viewer 64 text
output and paraLLEl-RDP.

```sh
git clone https://github.com/thelemmy/nemu64-test /tmp/nemu64-test
git -C /tmp/nemu64-test checkout 2084333b19399632d9f33a734b3c053392d60b65
(cd /tmp/nemu64-test && rustup toolchain install --no-self-update)
cargo build --locked --release -p pinch64-headless --features rdp
cargo xtask conformance walk /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-walk \
    --pinch64-source "$(git rev-parse HEAD)"
```

Compare the ordered `tests` arrays to the checked-in baseline; v2's input
identity and the guest-time summary are separate observations, not values to
copy from the historical run. Use the actual staged
executable, not a forwarding script whose digest cannot identify its target.
Bare executable names refer to files in the current directory, not `PATH`.
Supply the commit only for a binary built from that revision.

### Diagnose a guest stop

Without the hook a missing summary ends the run with an error, the last
report and text, no attributed skip and no new baseline. The pinned
[runner](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/tests/mod.rs#L717-L720)
sends each progress line in three pieces. Its [IS-Viewer writer](https://github.com/thelemmy/nemu64-test/blob/2084333b19399632d9f33a734b3c053392d60b65/src/isviewer.rs#L44-L50)
waits **before** the length store. The last piece can still be in flight at
a stop, so the last complete line may describe an earlier test.

First check the halt or increase an insufficient field budget in a fresh
directory. To walk past a reproducible blocker, use a separate patched
checkout and output directory. Keep the original report for comparison.

```sh
git -C /tmp/nemu64-test worktree add --detach /tmp/nemu64-diagnostic 2084333b19399632d9f33a734b3c053392d60b65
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
ROM source files, hook state, the built walker's SHA-256, guest field/render/engine
options, host OS/architecture/release and hashed compiler/renderer overrides.
When `src/tests/mod.rs` matches the pinned Git blob, `skip_patch_sha256` is
`null` and nonempty skip records are refused. For a changed runner the
walker checks that the patch applies in reverse and records the patch's
SHA-256. Other source edits are
fingerprinted without certifying their expectations. Ignored build output
is excluded. Use a clean, unmodified pin for ordinary baseline refreshes.

A changed binary, source, applied patch, relevant override or option refuses resume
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

`baseline.json` is a dated record for the Pinch64 source commit named under
[Current result](#current-result). When a change
moves a test out of `blocked` or `fail`, refresh `baseline.json` in the same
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

The checked-in walk ran the unmodified ROM on `main` at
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

The ROM's default build runs only its Base tests. Its Timing, Cycle and
other levels are Cargo features, which this walk leaves off.

## Provenance and license

nemu64-test is MIT-licensed (Copyright (c) 2021 lemmy-64). `skip.patch`
modifies that source and is offered under the same MIT terms.
[#38](https://github.com/boburning/pinch64/issues/38) owns this runner and
the diagnostic hook. Retire the corresponding part when upstream supplies
reliable progress synchronization or per-test filtering. Verify a forced
early stop and the ordered results after recovery before removing either.
The [Rust walker](../../crates/pinch64-conformance/src/walk) is original
Pinch64 code (GPL-3.0-or-later).
`baseline.json` holds test names and
failure messages that the ROM printed, and is compared against Pinch64's
behavior. Its expectations come from nemu64-test, not from Pinch64.

[n64-systemtest](https://github.com/lemmy-64/n64-systemtest/blob/196f5421173220eb2f63a7a99c64795dc0ea0698/README.md)
directs users to nemu64-test. The two histories share
[65abf15](https://github.com/thelemmy/nemu64-test/commit/65abf1591637174554495517242ca7ff29181955).
The [pinned revision](https://github.com/thelemmy/nemu64-test/commit/2084333b19399632d9f33a734b3c053392d60b65)
includes later work such as the [COP0 move timings](https://github.com/thelemmy/nemu64-test/blob/69a7a1415ccdb607f1b58b1cd73f1b44bf608c57/src/tests/timing/mod.rs#L403-L423).
The original suite was developed against hardware. Console verification of
individual additions remains unconfirmed. Investigate failures against
independent evidence before changing guest behavior.
