# Guest-kernel hybrid runtime (research)

This is an isolated experiment for [#4](https://github.com/boburning/pinch64/issues/4).
It is not a player feature, a default or an adoption candidate. The question:

> Can unfamiliar code and supported device or service operations execute
> through a compatible fallback inside the selected runtime, so that a missing
> recognition signature is not itself a reason execution stops?

## Design

The guest keeps its own kernel. Nothing recognizes a title, library or
service. `pinch64-core` still owns every device, the RDP, audio, saves, exceptions, TLB
and snapshots, and all RSP state. This crate replaces ordinary CPU
instructions and RSP words:

1. `csrc/interp.c` interprets live RDRAM words. It is the general fallback.
2. Entries visited 32 times are discovered from those words, translated to C,
   compiled by clang on a worker thread and used in later bursts. There are no
   symbols, signatures or per-title settings.
3. Device access, COP0, exceptions, TLB changes, and floating-point cases that
   are not plain return to the core's reference step, one instruction at a time.
4. `csrc/rsp_interp.c` interprets live IMEM words. Words that transfers often
   lead to are compiled on a worker thread (`src/rsp_code.rs`), as one function
   for all the words that direct control flow reaches from them and from the
   code already in use in the same program. It runs only while IMEM holds
   exactly those words. BREAK and the COP0 moves that act on something take the
   core's own RSP step.
5. RSP words that only wait for DPC_CURRENT to change pass their steady laps
   at once. No shape of loop is looked for. After a read of DPC_CURRENT, the
   core's own RSP step runs up to 15 words ahead. It runs only words that can
   set nothing but scalar registers: arithmetic, loads, jumps and branches. If
   they lead back to the read with those registers as they were, the lap is
   idle, and the registers and the position are put back. The register that
   the read sets may differ, because the read sets it again. An idle lap
   leaves every register and memory byte as it found them, so only host time
   changes. The bound of 15 words is above the waits seen in shipped
   microcode. A longer wait runs every lap. The one word that this looks for
   is the read of DPC_CURRENT itself.

RSP code has two compilers. `PINCH64_HYBRID_COMPILER=cranelift` uses the one
that the emulator already ships for RSP blocks, with control flow added
(`crates/pinch64-native/src/rsp/region.rs`). It needs no tool on the host, and
its cache keeps only guest words, which the next run compiles again. At most 512
regions are, so give each game its own directory. `clang`,
the default, is what earlier measurements used.

Interpreted code and what clang prepares expand the same per-instruction C in
`csrc/sem.h` and `csrc/rsp.h`. Cranelift code has its own lowering, except for
rare words, which call that C. None changes what a word does or costs, so
preparation, and how quickly it finishes, is meant never to change guest state.
Runs with prepared code used, partly withheld and fully withheld check that.

## Contract

This is C2, declared for the [speed
test](https://github.com/boburning/pinch64/issues/4#issuecomment-7939511874).
`reference/flat.rs` in the core implements it.

The runtime takes over at the first instruction the guest runs from KSEG0
RDRAM at or above `0x80000400`, or from RDRAM that the TLB maps. The boot ROM
runs on the unchanged core. From then on:

| Topic | Contract |
| --- | --- |
| CPU time | For every title: one CPU tick per instruction that this crate runs (`PINCH64_HYBRID_CPU`, in quarter ticks, at least 4), the time of 44 instructions for each instruction cache line filled (`PINCH64_HYBRID_FILL`) and for each data cache line (`PINCH64_HYBRID_DATA_FILL`), and the clocks beyond the first that the core charges for these: an integer multiply or divide, a floating-point operation, with its short cases for zero and powers of two, a load whose register the next word names, a store before another load or store, and CACHE operations by whether a store changed the line. None of this is fitted to a game. Accu64 measures 44 ticks for an instruction fill. For a data fill the core charges about 34 to 48, by the memory row and whether a changed line is written back, and 43 on average over the first fields of 57 games. The line records are 16 KiB in lines of 32 bytes and 8 KiB in lines of 16 bytes, direct mapped, indexed by virtual address and tagged by physical address. They hold no contents, only whether a store changed a data line. CACHE takes the lines that it invalidates out of them, and puts in the one that it creates. Simpler than the core: uncached code and data count as cached, and a changed line that a fill replaces costs nothing more. Index Writeback Invalidate of a changed line takes 17 clocks, what each of a row of them does, where one alone takes 10. Fill I takes one tick and fills nothing. No wait is counted between floating-point instructions that depend on each other, for a floating-point register just loaded, in a delay slot or at the end of a page. A load or store waits for the next word even if that word's line is not held yet. The write buffer never fills. Parts of a tick are carried to the next instruction. An instruction that takes the reference step pays the core's own cost, without cache fills or a wait for the next word. That covers devices, COP0, LL, SC and refused floating-point cases. A CPU that only waits for an interrupt goes on to the next edge, which can be past the slice's end, and uses up its request at an instruction a tick. |
| Interleaving | The CPU runs a slice of up to 3,072 ticks (`PINCH64_HYBRID_SLICE`), ending early at a timer, video line, interrupt, transfer completion or audio buffer end. Then the RSP runs to the same time, then the devices due by then act. An instruction that needs the reference step first brings the RSP and the devices to the CPU's time, and ends the slice. One that only the CPU can see does neither, unless it lets a waiting interrupt in: a read of Count, a word move of Index, EntryLo0, EntryLo1, PageMask, EntryHi, Status or EPC, TLBR, TLBWI, TLBP, ERET, a refused COP1 operation, and a load or store of MI_INTR_MASK. |
| RSP | 1.5 ticks for each word (`PINCH64_HYBRID_RSP`, in half ticks), with no pipeline or stalls. SP DMA copies at once and is never busy. |
| Drawing time | The core's, including what line fills and RSP DMA take from the RDP while it draws. Fills count when the devices next catch up, all at that time. The write-back of a changed line takes nothing from it. |
| Memory | Coherent. Neither cache holds data, so CACHE only checks its address and changes the line records. |
| FPU | Bit-exact results and exceptions, except that Inexact is not maintained. |
| Drawing | Deferred RDP output never changes guest time. An access that needs it pauses the burst, the host draws, and the same slice goes on. |
| Interrupts | Sampled between slices and before an instruction that brings the devices to the CPU's time, so at most one slice late. One that a write to Status or MI_INTR_MASK lets in ends the slice there. |
| Snapshots | All guest state is in the machine, including whether the runtime has taken over. A snapshot carries no prepared code and resumes without it. A build with the feature refuses snapshots from one without it. |

Code that depends on stale cache contents, exact instruction timing or the
Inexact flag is outside the contract. Prepared code covers KSEG0 only.
TLB-mapped code is interpreted. A prepared block starts only if the slice
has time for the longest that it can take, with every load and store filling a
line, so a slice's last part, and blocks of about 60 loads and stores or 40
doubleword divisions in full, are interpreted. Measure prepared CPU code
with that in mind. `PINCH64_HYBRID=rsp` prepares none.

## Use

Linux with clang on the path to build it, and to prepare code unless
`PINCH64_HYBRID=rsp` runs with `PINCH64_HYBRID_COMPILER=cranelift`. The feature is off unless both the build and the
environment ask for it.

```sh
cargo build --release -p pinch64-headless --features rdp,native-rsp,flat
PINCH64_HYBRID=interpret pinch64 cartridge run --render ROM
PINCH64_HYBRID=prepare PINCH64_HYBRID_CACHE=DIR pinch64 cartridge run --render ROM
```

`PINCH64_HYBRID_WITHHOLD=N` refuses one prepared region in `N`, chosen by
digest, so that it must run through the fallback. `1` refuses all of them.
`PINCH64_HYBRID=rsp` prepares RSP code only. `PINCH64_HYBRID_FIXED=1` uses the
cache as it is and compiles nothing, for timing. Counters go to standard error
at the end of a run. Prepared C and libraries are derived from game code. Keep
them private.

Prepared CPU code needs an x86-64-v2 host and RSP code from clang x86-64-v3 (AVX2).
Neither is checked. A cached library is used only if its manifest and its own
bytes have the digests recorded with them. That finds damage, not tampering.

`PINCH64_HYBRID_REQUEST=N` runs at most `N` instructions per request and
`PINCH64_HYBRID_RELOAD=N` saves and reloads the machine every `N` fields.
Neither may change anything a run reports. `PINCH64_HYBRID_EVERY_LAP=1` runs
every lap of RSP words that wait for DPC_CURRENT. It may change no guest
state, digest or picture. The RSP word and step counters do differ, so shares
of them are not comparable between the two.

`PINCH64_HYBRID_SWITCH=FIELD,FIELD,...` hands a running game from one machine to
the other. Fields count from where the run begins. The ordinary machine starts.
At each of these fields, in rising order, the other one takes over, so `0` alone
is the runtime throughout. It
takes over at the first place where nothing of an instruction is still to come,
usually within that field. Toward the runtime, changed data cache lines are
written to RDRAM, a running SP DMA completes, and the line records start empty.
Toward the ordinary machine, both caches, the RSP's record of its last issues
and the record of open RDRAM rows start empty, and a carried part of a tick is
dropped. These affect only timing. Everything else stays as it is. The game is
not asked and nothing about it is known.

On such a run another thread compiles the ordinary machine's RSP blocks. A block
that waits for it is interpreted, which takes the same guest time. RSP code that
the runtime has learned is compiled there too, before the ordinary machine first
reaches it: from every word of it, because a clock window can end at any. `PINCH64_HYBRID_RSP_WAITS=1` compiles each block when it is reached,
as the ordinary machine does by itself.

`PINCH64_HYBRID_SWITCH=auto` moves without being told when. The ordinary machine
starts the game. Once the game draws steadily, 10 graphics tasks in 60 fields, the runtime takes over, and hands
it back after 300 fields in which it has drawn nothing. That is longer than nearly
all pauses between scenes, because the ordinary machine can be too slow for one and
the sound would break up. After a longer pause the runtime takes over again right
after the second graphics task, if the game had drawn there for 300 fields. Should
the game draw again within 120 fields of the move back, the runtime may have been at
fault, or a pause just ended. The second time, or the first if the runtime had only
just taken over, the next try waits 600 fields, then twice as long each time up to a
limit. Each 1,800 fields of one stay on the runtime take such a doubt away, so pauses
further apart than that never add up, and a game that the runtime stops only after
that long is tried again soon each time. `src/auto.rs` has the
numbers. It does not notice a game that goes on drawing something wrong.
Headless runs report moves on standard error.

The test player (`cargo build --release -p pinch64-slint --features hybrid`,
which must be given its own `--profile`) takes the same setting. A state saved in
the session brings back where the game was running and what the rule had seen, so
the same moves follow after a load, an undo, a rewind or a pause. After a restart, or a
state read from a file, the ordinary machine starts again. Two-player rooms never
use the runtime. `PINCH64_STEP_LOG=FILE` has one line for each step, with the
machine that was to run it, the sound, and every `PINCH64_STEP_STATE` steps the
machine's digest. The player's `play_script` example plays from a schedule
without a window.

`PINCH64_HYBRID_GUARD=1` in the test player lets a second session, on a thread
that runs only when nothing else wants its CPU, repeat up to 12 of every 300 fields that the
runtime plays, with each interpreted CPU instruction and RSP stretch done again by the
core's own step. When they differ, when the runtime halts, or when the ordinary machine
draws where the runtime stood still for 300 fields, or for 5 seconds when each field takes far too
long, the game goes back 5 seconds and on from there on the ordinary machine until it
closes. For the next 20 seconds it goes further back if it crashes, or if it stands still
where the ordinary machine, started from further back, draws. The input is played again by
field, so a pause that moves can still be taken for a fault. A state from before the game
last saved is never entered. The second session draws nothing and has no renderer. It looks
into a standstill after 120 fields, so that its answer about the first one is mostly there at
300. Later ones take longer, because it starts further back. It needs a second machine in memory and 31 kept states, which share the
RDRAM pages that did not change, sees about 4% of the play, and can't prove a kept state
clean. `crates/pinch64-player/src/player/guard.rs` has the numbers.

## Tests

```sh
cargo test --release --manifest-path research/pinch64-hybrid-runtime/Cargo.toml
PINCH64_HYBRID=interpret python3 -I conformance/nemu64-test/walk.py SUITE PINCH64 OUT
```

`tests/semantics.rs` compares random programs, interpreted and prepared, with
the reference CPU after each program, masking Inexact, and the time and line
records after each burst with a separate model of both caches. It covers paired FPU
registers, COP1 off and every rounding mode. Other tests there have expected
values written by hand: code replaced by DMA, code that stores over itself while
prepared, a withheld region, and code beside and under deferred RDP output.
`tests/rsp.rs` compares single RSP words and programs, interpreted and
prepared by either compiler, with the core's own RSP words for random word budgets.
`tests/host.rs` checks that when the host draws, how much it asks for at once,
snapshots and prepared code leave guest state alone, with events placed on
the ticks where a drawing pause could reorder them. A guest that turns
interrupts off and on checks the same for steps that only the CPU can see, and
that they do not end slices. That comparison covers three costs of an
instruction and guests whose RSP polls the RDP and raises interrupts. Another checks the cost of an instruction. It also compares a guest
whose RSP waits for the RDP throughout, with laps passed and with every lap
run, while the host draws at once and deferred.
`tests/machine.rs` boots a small guest in a whole machine. It continues
snapshots in new machines, including from an exception vector,
and restores to before a code change. It also runs three RSP waits for the
RDP with their laps passed and with every lap run, interpreted and compiled,
and compares the machines. The RDP's commands include a Sync Full. A fourth
wait has its read in a branch's slot, and must pass no lap.
It moves a guest with changed cache lines, a running RSP task, SP DMA and a timer
interrupt between
the machines at uneven times and checks what both compute against values worked
out separately, and that a machine which never had the runtime goes on from the
handed-back state the same way. A second guest runs from mapped memory.
Neither draws, and neither uses the cartridge, controllers or sound while it
changes machines.
`tests/polls.rs` compares waits with laps passed against the same words run
one at a time, for several word costs and slice lengths. Its programs
include laps that only look idle: ones that count, store, use a vector or
COP0 word, or return to the read in a branch's slot. Some lap counts are
written by hand. It also compares 4,000 short random programs both ways.

The reference CPU is also what runs refused instructions, so agreement with it
is not independent. nemu64-test, whose expectations come from hardware, is the
independent check. Every remaining failure under this runtime must be a test of
cache contents or of Inexact. Its randomized FPU tests hash Inexact with the
result, so for those the comparison above is the evidence that only Inexact
differs. The suite visits most code too few times to prepare it, so prepared
code is checked mainly by the shared semantics and the comparisons above.
