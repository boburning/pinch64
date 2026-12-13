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
| [`baseline.json`](baseline.json) | `pinch64-nemu64-baseline` v1: the pinned ROM revision, the skip patch digest, the command, the ROM's own summary line, and `tests[]` in ROM order. |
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
diff conformance/nemu64-test/baseline.json /tmp/nemu64-walk/baseline.json
```

Use a fresh output directory for each walk. Each readable report updates
`output.txt` with the ROM's IS-Viewer text before checking the outcome.
A failed rebuild or host timeout leaves that last report available.
`skips.json` records attributed guest stops, including exhausted field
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

`--resume` starts from that `skips.json`, so an
interrupted walk can continue, and a finished one can be parsed again in one
round. Resume only with the same Pinch64 binary: a newer one may no longer
stop at a recorded test, so a refresh is always a full walk.

`baseline.json` is a dated record for the Pinch64 source commit named under
[Current result](#current-result). When a change
moves a test out of `blocked` or `fail`, refresh `baseline.json` in the same
PR and say why in the PR description. A test moving the other way is a
regression. Changes that merged before this baseline existed are picked up by
the next refresh.

## Current result

The walk used the RDRAM register load change for #387 at `e6ee62b019ae041e3183393818ad769435703229`,
which merges `main` `e815958`.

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
