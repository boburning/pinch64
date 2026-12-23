# Time split of the emulation thread

Measurement only. This branch is not for merge.

It adds timers to the research runtime and to the host's field loop, and
`split.py`, which turns two runs of a game into shares of the emulation
thread's CPU time: the CPU interpreter, RSP graphics tasks, RSP audio tasks,
the host's draw and publish steps, and the rest. It also prints how long the
thread was off the CPU in the machine loop, in draw and in publish. The tick
source is the x86-64 time stamp counter, so it builds for x86-64 Linux only.

## Build

    git submodule update --init --depth 1 third_party/parallel-rdp-standalone
    cargo build --release -p pinch64-headless --features rdp,native-rsp,hybrid

## Run

Use authorized game files and keep their paths and hashes private. For each
game, with `KEY` a short name and `OUT` a private scratch directory:

    # Warm-up, not timed. It fills the prepared RSP code in OUT/cache-KEY.
    PINCH64_HYBRID=rsp PINCH64_HYBRID_COMPILER=cranelift \
      PINCH64_HYBRID_CACHE=OUT/cache-KEY \
      pinch64 cartridge run --render --fields 3000 ROM

    # Timed.
    PINCH64_FIELD_CPU=1 PINCH64_HYBRID=rsp PINCH64_HYBRID_COMPILER=cranelift \
      PINCH64_HYBRID_CACHE=OUT/cache-KEY PINCH64_HYBRID_FIXED=1 \
      pinch64 cartridge run --render --fields 3000 ROM \
      > OUT/KEY.timed.out 2> OUT/KEY.timed.err

    # Untimed: the same with PINCH64_NO_PROFILE=1.
    PINCH64_NO_PROFILE=1 PINCH64_FIELD_CPU=1 PINCH64_HYBRID=rsp \
      PINCH64_HYBRID_COMPILER=cranelift PINCH64_HYBRID_CACHE=OUT/cache-KEY \
      PINCH64_HYBRID_FIXED=1 \
      pinch64 cartridge run --render --fields 3000 ROM \
      > OUT/KEY.untimed.out 2> OUT/KEY.untimed.err

Run one process at a time with nothing else heavy running. The two `.out`
files of a game must be byte-identical: the timers must not change the guest.

## Read

    python3 research/pinch64-hybrid/measure/split.py OUT KEY [KEY ...]

Shares are of the untimed run's thread CPU time from field 300 to the last.
Regions inside the machine loop are timed with the time stamp counter. If the
script reports that the thread was off the CPU for more than a few percent of
the loop, those shares hold waiting time and are not CPU shares.

## Inside the renderer calls

A second set of timers splits the host steps that call the renderer: a draw
the machine waits for, a publication of deferred output, and scan-out. Each is
split into phases, and the script prints each phase's CPU time and the time
the thread was off the CPU in it, per field. "Get RDRAM access from the
renderer" is where the renderer retires all submitted work before the host may
read or write guest memory.

Read the phases from this build and the shares above from the build before it:
the phase timers add cost that the script's correction does not remove, so
this build's shares are slightly off. "Extend" runs guest code inside a draw,
so its time is machine time counted under the draw.

## Early hand-off experiment

`PINCH64_RDP_EARLY=N` turns on the experiment that [D33](../../../docs/DECISIONS.md#d33-delivery-boundaries)
bounds. While the machine defers drawing output, it ends the request once N
commands are captured. The host hands them to the renderer, starts its work
without waiting, and the guest runs on. The wait falls where the host
publishes, as before. Without the variable nothing changes.

`PINCH64_RDP_EARLY_SYNC=always` syncs guest memory to the renderer at every
hand-off. By default a hand-off syncs only when the deferred commands touch a
page the guest changed, because the sync waits for work already handed over.

Guest output must be byte-identical with and without the variable. The script
prints the hand-offs as a fourth step, with the count that needed no sync.

