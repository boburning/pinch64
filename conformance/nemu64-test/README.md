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

Requirements: the nemu64-test toolchain (the nightly pinned in its
`rust-toolchain.toml`, with `rust-src`), and `nust64` 0.4.1 on `PATH`
(`cargo +stable install nust64 --version 0.4.1 --locked`). You also need a
Vulkan device; lavapipe works. Each round takes about 30 seconds on a cloud
container, and the walk on 67ca77b took 30 rounds.

```sh
git clone https://github.com/thelemmy/nemu64-test /tmp/nemu64-test
git -C /tmp/nemu64-test checkout 9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c
git -C /tmp/nemu64-test apply "$PWD/conformance/nemu64-test/skip.patch"
cargo build --locked --release -p pinch64-headless --features rdp
python3 -I conformance/nemu64-test/walk.py /tmp/nemu64-test target/release/pinch64 /tmp/nemu64-walk
diff conformance/nemu64-test/baseline.json /tmp/nemu64-walk/baseline.json
```

The walk also writes the ROM's full text to `output.txt` and the stops found
so far to `skips.json`. `--resume` starts from that `skips.json`, so an
interrupted walk can continue, and a finished one can be parsed again in one
round. Resume only with the same Pinch64 binary: a newer one may no longer
stop at a recorded test, so a refresh is always a full walk.

`baseline.json` is a dated record: it describes the `main` commit named under
[Current result](#current-result), and `main` can be ahead of it. When a change
moves a test out of `blocked` or `fail`, refresh `baseline.json` in the same
PR and say why in the PR description. A test moving the other way is a
regression. Changes that merged before this baseline existed are picked up by
the next refresh.

## Current result

The walk ran on `main` at `67ca77b`:

- 1,011 tests pass, none fail, and 29 are blocked. That is 1,040 entries, in which seven names appear twice.
- The ROM reports `Failed 0 of 4607 tests`. Every test that runs passes, so the gaps are all in the blocked list.

The blocked tests, grouped by the stop:

| Stop | Tests |
| --- | --- |
| `CACHE` operations 0xBC49 / 0xBC41 not supported | `cache: Cache write unused bits`, and 10 `TLB: ... split 4K PFN` / `... on next PFN` / `branch in branch` tests that prepare the instruction cache |
| Branch or jump in a jump's delay slot | 7 `... Within delay slot of J/JALR` tests |
| MI Repeat mode stores | `MI Repeat: SB`, `SH`, `SW`, `Wrap2KiB` |
| PIF RAM CPU loads at 0x1FC007C0 | `pifram: SW`, `LB`, `LH` |
| RDRAM register aperture loads at 0x03F00000 | `rdram-regs: Read 0x00`, `Read more` |
| XKPHYS load at the top of the 32-bit physical range (0x900000007FFFFFF8) | `Loads from 64 bit address (0x90xxxxxx_xxxxxxxx) (limits)` |
| CPU store to the PIF boot ROM at 0x1FC00000 | `cart-writing: Write32 (outside of ROM), Read32` |

`baseline.json` gives each stop's exact detail and PC.

## Provenance and license

nemu64-test is MIT-licensed (Copyright (c) 2021 lemmy-64). `skip.patch`
modifies that source and is offered under the same MIT terms. The patch exists
because the ROM has no way to skip a test. It is owned with this runner under
[#28](https://github.com/boburning/pinch64/issues/28). Remove it once no test
is blocked, or when the ROM gains its own skip list. `walk.py` is
original Pinch64 code (GPL-3.0-or-later). `baseline.json` holds test names and
failure messages that the ROM printed, and is compared against Pinch64's
behavior. Its expectations come from nemu64-test, not from Pinch64.
nemu64-test is a fork of n64-systemtest, which was written against real
hardware. The pinned fork has a single commit, so whether its added tests were
checked on hardware is not established. A `fail` there is a lead to check
against other evidence, not proof of a Pinch64 defect.
