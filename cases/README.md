# Diagnostic cases

Each case directory holds redistributable inputs, a reviewed derivation of the
expected observations, and a machine-readable manifest. The headless command runs
a manifest through the real core and reports one explicit outcome per case.

```sh
cargo run --locked -p pinch64-headless -- case run cases/m0-integer-seed/case.json
cargo run --locked -p pinch64-headless -- case run --format json cases/m0-integer-seed/case.json
cargo run --locked -p pinch64-headless -- case run cases/m0-integer-seed/mismatch-control.json
cargo run --locked -p pinch64-headless -- case run cases/m1-input-video-audio/case.json
cargo test --locked -p pinch64-headless --test cases --test m1_case
```

| Case | Purpose | Correct result |
| --- | --- | --- |
| [`m0-integer-seed/case.json`](m0-integer-seed/README.md) | Original MIPS III integer program with documentation-derived expectations | `pass` |
| `m0-integer-seed/mismatch-control.json` | Deliberate negative control: the same case with r10 expected as `0x38` instead of the derived `0x37` | `fail`, first mismatch `gpr.r10` |
| [`m1-input-video-audio/case.json`](m1-input-video-audio/README.md) | Original M1 program: controller input through SI and the PIF, a button-coloured framebuffer shown by the VI and AI PCM, with documentation-derived expectations (version 2 manifest) | `pass` |

A case README owns the provenance and derivation of its expected values. Its
manifest must carry exactly those values; `tests/cases.rs` checks this for the
seed case and `tests/m1_case.rs` for the M1 case. Never regenerate expectations
from Pinch64 output.

## Command

`pinch64 case run [OPTIONS] <MANIFEST>...` runs each manifest in order.

| Option | Meaning |
| --- | --- |
| `--format text\|json` | Output encoding. Text is for people; JSON is the stable `pinch64-result` v1 contract below. |
| `--instruction-budget N` | Override each manifest's retired-instruction budget. Exhausting it before completion is `timed_out`. |
| `--trace-budget N` | Record up to N retired instruction PCs per case (default 0, off). Further entries in the requested window count as dropped. |
| `--trace-from-retired N` | Start recording at the instruction whose pre-retirement count is N. Requires a positive trace budget. Earlier PCs are omitted without counting as dropped. |
| `--skip CASE_ID` | Report that case as `skip` without running it. The result keeps the manifest's declarations; a manifest that cannot be read and identified is an `error`, never a skip. |

Exit status is 0 only when at least one case passed and every other selected case
was explicitly skipped. Any `fail`, `unsupported`, `timed_out` or `error`, or a
run with no pass, exits 1. Command-line usage errors exit 2.

For a suspect interval, request a bounded excerpt while still executing the
same case and comparing the same end state. Use JSON for the PC entries. The
reported `first_mismatch` is the first failed declared comparison at the
observation boundary. The trace can help investigate the earlier divergence.

```sh
pinch64 case run --format json --trace-from-retired 65 --trace-budget 4 cases/m0-integer-seed/case.json
```

The command reads at most 1 MiB (1,048,576 bytes) from each manifest and from
each program before decoding or hashing it. A larger input is an `error`. These
are host bounds of this command, not limits of the case format. The guest loader
separately rejects a program that does not fit its environment, as an `error`.

## Outcomes

| Outcome | Produced when |
| --- | --- |
| `pass` | The declared stop PC was reached after the backend executed or attempted guest work, and every declared comparison was performed and equal. The comparison set is never empty. |
| `fail` | A comparison differed, or a guest exception (currently an address error) ended execution before the declared completion. |
| `skip` | `--skip` selected the case out. Establishes no behavior. |
| `unsupported` | The requested backend or a required capability is unavailable, execution reached an instruction, address or optimized path the build does not cover, or a declared observation is outside what the build can observe. Nothing substitutes for the missing coverage. |
| `timed_out` | The instruction budget ran out before the declared completion. No comparisons are performed. |
| `error` | The manifest is unreadable, malformed, of an unknown format or version, or has no expectations; the program does not match its content hash; the loader rejects it; the declared stop was reached before any guest instruction was attempted; or execution stopped for a reason the runner does not schedule. |

Only `pass` counts as covered behavior. A process exit status, a reached PC or an
absence of mismatches does not establish a pass on its own.

## Case manifest: `pinch64-case` version 1

JSON. Every structure below is a JSON object; an array in its place is an
`error`. A duplicate member name at any depth is an `error`, so a later
duplicate cannot replace a declaration. All 64-bit and address values are
`0x`-prefixed strings of hexadecimal digits, where a single `_` may separate two
digits, because JSON numbers cannot carry every 64-bit value. Signs, other
characters and leading, trailing or repeated separators are rejected. Named
values (`expectation_basis`, `environment`, `comparison`) are JSON strings only.
An optional field is either absent or a value of its type; `null` is an `error`.

| Field | Meaning |
| --- | --- |
| `format`, `version` | `"pinch64-case"` and `1`. Read first: another format is an `error`, and any other version is an `error` naming the version this build reads. |
| `id`, `description` | Stable case identifier (used by `--skip`) and a human summary. |
| `origin` | `source`, `license`, `provenance` (the document holding the derivation) and `expectation_basis`: one of `hardware-measured`, `documentation-derived`, `independently-cross-checked`, `inferred`, `regression-only`. |
| `content` | `program`: a path relative to the manifest, without `..`. `sha256`: its content identity, checked before execution. |
| `initial_state` | `environment` (`m0-direct-test-load` for 16 KiB RDRAM or `m1-direct-test-load` for 4 MiB RDRAM, both direct test loaders), `load_physical` and `entry_pc`. The result also reports the core's state digest after loading. |
| `requires` | `backend` (this build executes only `reference`) and `capabilities` (this build provides `cpu.reference-interpreter` and `environment.<selected environment>`). |
| `completion` | `stop_at_pc`: the full 64-bit virtual PC about to execute when the case is complete. `instruction_budget`: the default protective budget. |
| `expected` | `retired` (optional count), `registers` (ordered `{gpr, value}` entries for r0–r31) and `memory` (ordered `{physical, bytes}` entries: hexadecimal byte pairs, optionally space-separated, in ascending address order). At least one entry is required. |
| `comparison` | `"exact"`: every declared observation must equal its expectation. |

Version 1 declares no optional extensions, so unknown fields are an `error`. A
change in field meaning or a new required field needs a new version; additive
fields need either a new version or an explicit extension rule in this document.
Pre-release versions may be retired rather than read forever.

## Case manifest version 2

Version 2 adds the required `m1` record for `m1-direct-test-load`. The other
fields and validation rules above remain in effect. V1 files keep their original
behavior. New device expectations contribute individual fields to the existing
comparison result and count. Formats with unknown or duplicate members are
rejected.

- `controller_inputs` lists `{retired,buttons,x,y}` objects in strictly
  increasing guest retirement order. Input is applied before executing the
  instruction at that boundary. The command reports a non-pass when declared
  completion comes before a remaining input.
- `video` compares `width`, `height`, and the packed row-major RGBA5551 bytes.
  Declare either `rgba5551_be` as hex byte pairs, or `sha256` of those bytes.
- `audio` compares `clock_hz`, `clocks_per_sample`, the frame count, and the
  signed stereo PCM. Declare either `samples` as signed 16-bit stereo pairs,
  or `frames` and `sha256` of the interleaved big-endian pairs.
- `last_controller_sample` compares the pre-instruction retirement position of
  the last SI read request.

The device capabilities are `m1.si-controller`, `m1.vi-rgba5551`, and
`m1.ai-pcm`. They apply to the M1 diagnostic environment. A missing required
scanout, audio batch or sample is an unavailable observation.

## Result: `pinch64-result` version 1

`--format json` prints one document per invocation.

| Field | Meaning |
| --- | --- |
| `format`, `version` | `"pinch64-result"` and `1`. Consumers reject other versions. |
| `pinch64_version`, `host` | Build version and actual host `os`/`arch` (Rust's `std::env::consts`). |
| `cases[]` | One entry per selected manifest, in command order. |
| `summary` | `selected` (the coverage denominator, including skips) and a count for every outcome. |

Each case entry contains:

| Field | Meaning |
| --- | --- |
| `manifest`, `case` | Manifest path and case id (`null` if the manifest could not be identified). |
| `outcome`, `reason` | One outcome from the table above; `reason` explains every non-pass and is `null` on a pass. |
| `expectation_basis` | Copied from the manifest so consumers can weigh the evidence. |
| `initial_state` | Environment, actual program SHA-256, load address, entry PC and post-load `state_digest`; `null` when the program was not read, including on a skip. |
| `backend` | `requested`, actually `executed` and `fallback`. `executed` is `null` when no guest instruction ran or was attempted, for example a stop at a boundary before the first instruction. A first instruction that faults or lacks coverage was attempted. |
| `missing_capabilities` | Required capabilities this build lacks. |
| `completion` | `declared_stop_pc`, `reached`, actual `stop_reason` and `stop_detail`, and the final `pc` and total `retired`. |
| `budgets` | `instructions` (`limit`, `used`, `exhausted`) and `trace` (`limit`, `recorded`, `dropped`, `truncated`, and `from_retired` when requested). |
| `comparisons` | `expected`, `performed`, `passed`, `failed`, `unavailable` fields, all `mismatches` and the `first_mismatch` (`field`, `expected`, `actual`, guest `pc` and `retired` at the observation). |
| `trace` | `null` when tracing is off or the case never reached execution. Otherwise, a list of `{retired, pc}` entries with each instruction's pre-retirement count. The list is empty when no instructions retire in the requested window. |
| `reproduce` | The command that reruns this case with the same overrides and, for a skip, the same `--skip`. Option values are joined to their flag (`--skip=ID`), `--` precedes the manifest, and arguments are quoted for a POSIX shell when needed, so values and paths that begin with `-` or contain spaces rerun unchanged. |

Within version 1, later builds may add fields; consumers must ignore fields they
do not know and must never infer a pass from a missing field. Removing or
changing a field's meaning requires version 2. Trace truncation alone does not
change the outcome: a case whose required work and comparisons all completed
still passes, with `truncated: true` recorded.
