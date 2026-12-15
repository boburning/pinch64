# nemu64-test baseline

[nemu64-test](https://github.com/thelemmy/nemu64-test) (n64-systemtest) is a
hardware test ROM for the CPU, COP0/COP1, TLB, caches, RSP, RDP and the
memory-mapped interfaces. Pinch64 runs the whole ROM as one headless session,
and [`baseline.json`](baseline.json) records the per-test result. Every test
the ROM starts or skips has its own entry, in ROM order. A mechanism Pinch64
does not model yet shows up as a `blocked` test or a `fail`, so gaps are
visible.

## What is tracked

| File | Contents |
| --- | --- |
| [`baseline.json`](baseline.json) | Historical `pinch64-nemu64-baseline` v1: the pinned ROM revision, skip patch digest, command, ROM summary and `tests[]` in ROM order. New walks write v2 with the input identity and final-round observations described below. |
| [`walk.py`](walk.py) | The runner (Python 3 standard library only). |
| [`skip.patch`](skip.patch) | A 14-line runner hook for the pinned ROM source. |

The ROM is not committed. Each `tests[]` entry has a `name` and a `status`.
Some names belong to more than one test, so a repeated name also carries
`occurrence` (2 for the second test with that name).

- `pass`: the test ran and reported no failure.
- `fail`: the test ran and reported a failure. `failures[]` lists the input and the ROM's message for each failure, including any continuation lines, and `kind` when the failure was an exception.
- `blocked`: the test was skipped because Pinch64 stopped inside a test with this name, with an unsupported exit or no summary within the field budget. `stop` gives the halt kind, detail and guest PC. The ROM never ran the test to completion, so the result says nothing about its expectations. When two tests share a name, both are skipped and both carry the stop, although only one of them caused it.

The ROM's summary counts its own checks (parameterized inputs count
separately). It does not count blocked tests, because they were skipped. The
walk stops with an error if its failure count disagrees with that summary,
if a failure report does not name the running test, or if a stop comes after
a skipped test instead of inside a running one.

## How the walk works

`cartridge run` stops at the first unsupported operation, so one stop would
hide every test after it. `walk.py` repeats these steps until the ROM prints its summary:

1. Build the ROM with the tests that have stopped Pinch64 so far listed in the build-time variable `NEMU64_SKIP_TESTS`.
2. Run it with the Expansion Pak (the ROM assumes an 8 MiB heap), an IS-Viewer 64 for its text output, and the paraLLEl-RDP renderer.
3. If Pinch64 stops, record the test that printed `Running ...` last as blocked, together with the stop.

`skip.patch` makes the ROM print `Skipping NAME...` for a listed test instead
of running it. It also waits for PI idle after each `Running NAME...` line, so
the name reaches the host before the test can stop the machine. The test
bodies and their expectations are unchanged. A skip matches by name, so it
also skips any other test with the same name. A skipped test also leaves out
its side effects, so a later test's result can depend on which tests were
skipped.

## Reproduce

Check the parser, round handling and host deadlines without building the ROM:

```sh
python3 -I -B -m unittest discover -s conformance/nemu64-test
```

Requirements: the nemu64-test toolchain (the nightly pinned in its
`rust-toolchain.toml`, with `rust-src`), and `nust64` 0.4.1 on `PATH`
(`cargo +stable install nust64 --version 0.4.1 --locked`). You also need a
Vulkan device; lavapipe works. Each round takes about 30 seconds on a cloud
container. The walk on e83988d took 10 rounds.

```sh
git clone https://github.com/thelemmy/nemu64-test /tmp/nemu64-test
git -C /tmp/nemu64-test checkout 9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c
git -C /tmp/nemu64-test apply "$PWD/conformance/nemu64-test/skip.patch"
cargo build --locked --release -p pinch64-headless --features rdp
python3 -I conformance/nemu64-test/walk.py /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-walk
```

Compare the ordered `tests` arrays to the checked-in baseline; v2's input
identity and the guest-time summary are separate observations, not values to
copy from the historical run. Pass `--engine native` for a build with
`native-cpu`; this uses the production option directly. Use the actual staged
executable, not a forwarding script whose digest cannot identify its target.
Bare executable names refer to files in the current directory, not `PATH`.

Use a fresh output directory outside the ROM source checkout for each walk.
Existing walk outputs are refused unless `--resume` is explicit; a failed
fresh run cannot leave an older baseline looking like its result. Each readable report updates
`output.txt` with the ROM's IS-Viewer text before checking the outcome.
A failed rebuild or host timeout leaves that last report available.
`report.json` retains the last validated, unchanged-input production report,
including the exact ROM digest and any actual execution counters. Its scope is
that round. `skips.json` records attributed guest stops, including exhausted field
budgets. Running a test already in the skip set ends the walk with a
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
ROM source files, the applied skip patch, walker content, guest field/render/engine
options, host OS/architecture/release and hashed compiler/renderer overrides.
The patch must pass a reverse-application check. Source edits beyond the patch
are fingerprinted, not certified as upstream expectations. Use the documented
pin and patch for baseline refreshes. Ignored build output is excluded.

A changed binary, source, patch, relevant override or option refuses resume
before executing the ROM or changing existing output. Inputs are checked again
around each round before publishing skips or a baseline. Host deadlines may
change because host timeouts never become guest skips. Legacy bare skip maps
cannot establish identity and are refused; preserve them and start a fresh
directory. Do not copy their skips into a new run. Resume records are replaced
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
python3 -I conformance/nemu64-test/walk.py /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-explained \
    --explain-stops "$reader"
```

After recording a blocked test the walker looks for a CPU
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

The walk used the RDRAM register load change for #387 at `e6ee62b019ae041e3183393818ad769435703229`,
which merges `main` `e815958`. This v1 record predates enforced run identity;
it has not been relabeled with metadata from a later build.

- 1,038 tests pass, none fail, and 2 are blocked. That is 1,040 entries, in which seven names appear twice.
- The ROM reports `Failed 0 of 4635 tests`. Every test that runs passes, so the gaps are all in the blocked list.

The blocked tests, grouped by the stop:

| Stop | Tests | Issue |
| --- | --- | --- |
| Not-taken conditional branch in a J delay slot | `BEQ: Within delay slot of J, but not taken`, `BGEZAL: Within delay slot of J, but not taken` | #391 |

`baseline.json` gives each stop's exact detail and PC. Build the
[original VR4300 probes](../vr4300-delay-slot/README.md) to capture both
nested branch cases on a console.

## Provenance and license

nemu64-test is MIT-licensed (Copyright (c) 2021 lemmy-64). `skip.patch`
modifies that source and is offered under the same MIT terms. The patch exists
because the ROM has no way to skip a test. It is owned with this runner under
[#28](https://github.com/boburning/pinch64/issues/28). Remove it once no test
is blocked, or when the ROM gains its own skip list. `walk.py` is
original Pinch64 code (GPL-3.0-or-later). `baseline.json` holds test names and
failure messages that the ROM printed, and is compared against Pinch64's
behavior. Its expectations come from nemu64-test, not from Pinch64.

[n64-systemtest](https://github.com/lemmy-64/n64-systemtest/blob/196f5421173220eb2f63a7a99c64795dc0ea0698/README.md)
directs users to nemu64-test. The two histories share
[65abf15](https://github.com/thelemmy/nemu64-test/commit/65abf1591637174554495517242ca7ff29181955).
The [pinned revision](https://github.com/thelemmy/nemu64-test/commit/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c)
includes later work such as the [COP0 move timings](https://github.com/thelemmy/nemu64-test/blob/69a7a1415ccdb607f1b58b1cd73f1b44bf608c57/src/tests/timing/mod.rs#L403-L423).
The original suite was developed against hardware. Console verification of
individual additions remains unconfirmed. Investigate failures against
independent evidence before changing guest behavior.
