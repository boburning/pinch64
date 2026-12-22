# Guest-kernel hybrid runtime (research)

This is an isolated experiment for [#4](https://github.com/boburning/pinch64/issues/4).
It is not a player feature, a default or an adoption candidate. The question:

> Can unfamiliar code and supported device or service operations execute
> through a compatible fallback inside the selected runtime, so that a missing
> recognition signature is not itself a reason execution stops?

## Design

The guest keeps its own kernel. Nothing recognizes a title, library or
service. `pinch64-core` still owns every device, the RSP, RDP, audio, saves,
exceptions, TLB and snapshots. This crate replaces only ordinary CPU
instructions:

1. `csrc/interp.c` interprets live RDRAM words. It is the general fallback.
2. Entries visited 32 times are discovered from those words, translated to C,
   compiled by clang on a worker thread and used in later bursts. There are no
   symbols, signatures or per-title settings.
3. Device access, COP0, exceptions, TLB changes, and floating-point cases that
   are not plain return to the core's reference step, one instruction at a time.

Interpreted and prepared code expand the same per-instruction C in
`csrc/sem.h`. They stop at the same instructions, so preparation, and how
quickly it finishes, cannot change guest state.

## Contract

The runtime takes over at the first instruction the guest runs from KSEG0
RDRAM at or above `0x80000400`. The boot ROM runs on the unchanged core.
From then on:

| Topic | Contract |
| --- | --- |
| CPU time | Two CPU ticks per ordinary instruction for every title. No cache, interlock or multiply cost. |
| Interleaving | The CPU runs at most 1,024 instructions, then devices, RSP and RDP catch up. An instruction that needs the reference step ends a burst early. |
| Memory | Coherent. Neither cache is modeled and CACHE only checks its address. |
| FPU | Bit-exact results and exceptions, except that Inexact is not maintained. |
| Interrupts | Sampled between bursts and reference steps. |
| Snapshots | All guest state is in the machine. A snapshot carries no prepared code and resumes without it. |

Code that depends on stale cache contents, exact instruction timing or the
Inexact flag is outside the contract. Prepared code covers KSEG0 only.
TLB-mapped code is interpreted.

## Use

Linux with clang on the path. The feature is off unless both the build and the
environment ask for it.

```sh
cargo build --release -p pinch64-headless --features rdp,native-rsp,hybrid
PINCH64_HYBRID=interpret pinch64 cartridge run --render ROM
PINCH64_HYBRID=prepare PINCH64_HYBRID_CACHE=DIR pinch64 cartridge run --render ROM
```

`PINCH64_HYBRID_WITHHOLD=N` refuses one prepared region in `N`, chosen by
digest, so that it must run through the fallback. `1` refuses all of them.
Counters go to standard error at the end of a run. Prepared C and libraries
are derived from game code. Keep them private.

## Tests

```sh
cargo test --release --manifest-path research/pinch64-hybrid/Cargo.toml
PINCH64_HYBRID=interpret python3 -I conformance/nemu64-test/walk.py SUITE PINCH64 OUT
```

The Rust tests compare random programs, interpreted and prepared, with the
reference CPU after each program. Other tests have expected values written by
hand: code replaced by DMA, code that stores over itself while prepared, a
withheld region and a page closed to reads. The hardware suite is the
independent check. Its remaining failures under this runtime must all be
cache contents or Inexact.
