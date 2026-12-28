# Reference CPU and cartridge diagnostics

Use the [headless setup](DEVELOPMENT.md#bootstrap-and-build-inputs) before
running these focused tests. [Architecture](ARCHITECTURE.md#modeled-machine-profiles)
defines the modeled behavior. The observations below describe specific fixtures
and the sources behind their expectations. Current cartridge boot and field
qualification have their own [testing guidance](TESTING.md#cold-cartridge-boot-diagnostic).

## Reference stepping and restoration

```sh
cargo test --locked -p pinch64-core --test reference
```

The first-party directed program is encoded in the test as documented MIPS
instruction words. The test runs its KSEG1 branch and integer load/store path,
records two inputs at its live delay slot, and verifies completion, direct state
observations, repeatability, and restored continuation. It also exercises
before-effect exits for an unaligned store and a missing instruction.

For a direct-load case use `Machine::load_test_program` with aligned big-endian
program bytes and an aligned KSEG1 entry within them. The initial modeled RAM
window is physical `0x0000` through `0x3fff`. Call `Machine::run` with a full
virtual stop PC and an instruction budget. Inspect the actual exit, retired
work, CPU fields and physical RAM. This direct-load diagnostic checks the M0
subset. It does not establish cartridge boot, exception delivery, cache or
device behavior, or cycle accuracy.

The interpreter covers LUI, ORI, ADDIU, ADDU, NOR, SLL, SRL, SRA, SLT, SLTU,
SW, SB, LW, LB, LBU, BNE, and BEQ. The reference path also implements ANDI, LH,
LHU, SH, J, JAL, and JR for packed values and subroutines.
Instruction and word operations follow MIPS IV
Instruction Set rev. 3.2 Appendix A, with KSEG1 and big-endian behavior scoped
by NEC VR4300 User's Manual U10504EJ7V0UM00 §§1.4.4, 3.2.3, and 5.2.6. The
covered load/store/fetch range is the checked RAM window. The reference backend
returns an explicit exit for instructions or addresses outside its subset.

The M2 reference path supports LWU for the modeled word-load addresses and
aligned LD/SD for KSEG1 RAM. These use the MIPS III instruction forms in
MIPS IV Instruction Set rev. 3.2, Appendix A, entries LWU (A-104), LD (A-80)
and SD (A-126). Doubleword device transactions are outside this subset.
The directed tests check big-endian byte order, word extension, and
before-effect exits that preserve an unretired delay slot. Run
`cargo test --locked -p pinch64-core --test cpu aligned_load_store::`. These
expectations are documentation-derived.

BEQL, BNEL, BLEZL and BGTZL use the branch-likely rules in MIPS IV
Instruction Set rev. 3.2, Appendix A. A taken branch leaves a live delay slot
for boundary observation, restore and fault reporting. An untaken branch
annuls the slot, so the next retirement is at PC+8. Check both paths with
`cargo test --locked -p pinch64-core --test reference branch_likely`.

The reference signed branches cover BLEZ/BGTZ and the REGIMM
BLTZ/BGEZ families, including likely and link forms. A REGIMM link
writes GPR 31 before the slot, even on a fall-through or annulled path.
JALR writes its selected link register and executes the slot before
transferring. See MIPS IV rev. 3.2 Appendix A and NEC VR4300 User's Manual
U10504EJ7V0UM00 chapter 16. The directed `reference` tests cover both
paths, full-width predicates, indirect call/return and before-effect
exits for uncovered encodings and non-restartable register overlaps. The
NEC 64-bit BLEZ/BLEZL pseudocode on pp. 393–394 prints a conjunction
between sign and zero tests. The entries' prose and MIPS IV A-42/A-43
agree on less than or equal to zero. The directed tests use those
predicates, with no new hardware measurement.

The reference shift cases in `cargo test --locked -p pinch64-core
--test cpu reference_shifts::` cover the word and doubleword variable count masks,
sign extension, arithmetic fill and the extended immediate encodings.
The COP0-enabled cases exercise non-sign-extended right-shift operands
using the VR4300 hardware probes for immediate shifts and the pinned ares
comparator for variable shifts. Separate portable diagnostic cases
exercise precise unsupported exits for those operands.
[Reference CPU behavior](ARCHITECTURE.md#kernel-address-error-test-profile)

The COP0 address-error test profile exercises exception entry, guest handler
fetch and ERET with `cargo test --locked -p pinch64-core --test system_control cop0_address_error::`.
The source is NEC VR4300 User's Manual U10504EJ7V0UM00 §§5.2, 5.4.6,
6.3.5–7, 6.4.2 and 6.4.7. Nested EXL behavior was cross-checked against QEMU
at `698104725efad4b29079d857dfdebbd804e34c99`, in
`target/mips/tcg/system/tlb_helper.c`. The harness uses authored instruction
words in checked RAM and preserves the M0/M1 test loaders and M1 byte format.

`cargo test --locked -p pinch64-core --test system_control cop0_timer::` controls COP0 Count
and Compare through guest instructions. It checks wraparound, pending-bit
order at a deterministic event boundary, persistence across further
retirements, and acknowledgement after restore. Expectations follow NEC
VR4300 §§6.3.3–6.3.4 and the profile's retirement-based test clock.
The [nemu64-test Compare source](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/cop0/compare.rs)
cross-checks the future-match rule. Its past-target pending assertion
samples only when Count is below the past target. Pinch64's directed case
reads Cause directly after writing a past Compare value.

The kernel and cartridge profiles also cover word and doubleword
multiply, plus full-width HI/LO transfers. `reference_hi_lo` checks
signed and unsigned product halves, sign extension of each word half,
zero-register destinations, and restore before product readback. For
non-sign-extended inputs, the pinned VR4300 tests show MULT takes the
64-bit RS and the signed low 35 bits of RT. MULTU takes the low unsigned
word of each input. The reference keeps the low 64 product bits and
sign-extends each HI/LO word. The pinned ares implementation uses the
same operand widths. The reference makes the complete product available
after retirement. Multiply latency and pipeline hazards remain
unqualified.
[Pinned VR4300 multiply probes](https://github.com/thelemmy/nemu64-test/blob/9a8b9f7d94ee2f6f57d7feed70c98c22cdc30e6c/src/tests/arithmetic/mul.rs) ·
[Pinned ares multiply](https://github.com/ares-emulator/ares/blob/99a40a48677075c4b6b120ef69c656fe48fbed98/ares/n64/cpu/interpreter-ipu.cpp#L634-L647)

## Stop, step and continue

A debugger drives the reference engine with `Machine::run`. These are the
semantics it can rely on, checked on cartridge code by
`cargo test --locked -p pinch64-core --test cpu debug_stops::`.

- **Breakpoints.** `RunRequest::stop_at` stops before the instruction at that PC is fetched, and the report is `ReachedPc`. A stop at the current PC retires nothing. To continue, run one instruction with no stop, then run to the breakpoint again.
- **Delay slots.** A stop or step at a delay slot reports the pending branch in `CpuObservation::delay_slot`. A jump-and-link has already written its link register by then.
- **Faults.** Stepping a faulting instruction retires nothing and delivers the exception. EPC follows the CPU rules, not the step. Outside a delay slot with EXL clear, EPC is the faulting instruction and Cause.BD is clear (checked here). In a delay slot, EPC is the branch and BD is set (`cop0_tlb_exceptions`). With EXL already set, EPC keeps its earlier value.
- **Loops.** A breakpoint at any PC of a loop is hit on every pass. That includes a `b .` idle loop, which a run may otherwise retire in bulk. The bulk paths check the stop before they inspect the loop, so a `j .` loop stops the same way.
- **No side effects.** Stopping, stepping and continuing reach the same state digest and guest time as an uninterrupted run of the same number of instructions. Integer IR stops at the same counts.

The expectations come from the disassembly of the
[crash](../crates/pinch64-headless/tests/fixtures/libdragon-crash/README.md)
and [overlay](../crates/pinch64-headless/tests/fixtures/libdragon-overlay/README.md)
fixtures, MIPS IV Instruction Set rev. 3.2 Appendix A, and NEC VR4300 User's
Manual U10504EJ7V0UM00 chapter 6. Data watchpoints are COP0 WatchLo/WatchHi
guest behavior; host data breakpoints, the native engine and a remote
debugger protocol are not qualified here.

## GDB remote

`cartridge gdb --listen 127.0.0.1:PORT IMAGE` boots the image as
`cartridge boot` does and serves one GDB remote protocol client. It uses
the stop and step contract above. It accepts only a loopback address and
exits 0 when the client detaches, kills or disconnects. Port 0 picks a free
port, and stderr prints the bound address. `--is-viewer` forwards the
guest's text to stdout.

```sh
pinch64 cartridge gdb --is-viewer --listen 127.0.0.1:2345 crash.z64 &
gdb-multiarch crash.elf -ex 'target remote 127.0.0.1:2345'
```

What the stub supports:

- **Registers.** An explicit 64-bit target description, `mips:4000`, with GDB's MIPS numbering. The 32 GPRs, status, lo, hi, badvaddr, cause and pc are read without a guest access. FPRs, fcsr and fir are reported as unavailable.
- **Memory.** Reads cover KSEG0 and KSEG1 RAM only. Any other address returns an error, and no read makes a guest access.
- **Execution.** Single steps, continue, software breakpoints (`Z0`) and Ctrl-C. Breakpoints are kept by the stub, never written into guest memory. With more than one breakpoint, continue runs one instruction per request.
- **Stops.** A delivered guest exception other than an interrupt stops the client before the guest's handler runs: SIGSEGV for TLB, address and watch faults, SIGILL for reserved instructions and unusable coprocessors, SIGFPE for integer overflow and floating-point exceptions, SIGTRAP for break, trap and syscall. Any other stop that `cartridge boot` would report, such as an unsupported instruction, gives SIGABRT. Continue lets the guest take its interrupts, and a single step that delivers one stops on the vector with SIGTRAP.
- **Refused.** Register and memory writes, watchpoints, threads and the integer IR and native engines.

`homebrew_gdb` in `tests/cartridge_run` drives the crash fixture through the protocol. GDB 15.1 (`gdb-multiarch`) was checked by hand with the same session: break at `store_result`, `bt` naming `main`, `stepi` into SIGSEGV with cause `0xc` and badvaddr 0, `x/2i`, Ctrl-C and detach.

## Cartridge image inspection

```sh
cargo run --locked -p pinch64-headless -- cartridge inspect path/to/image.z64
cargo run --locked -p pinch64-headless -- cartridge inspect --format json path/to/image.z64
cargo test --locked -p pinch64-headless --test cli cartridge_inspection
```

The command reads raw cartridge images without modifying the input. It reports
the canonical SHA-256, byte count, raw header entry word, hexadecimal game code,
and ROM version. The byte signatures `80371240`, `37804012`, and `40123780`
select native big-endian, swapped halfwords, and reversed words, respectively.
Identity covers every normalized byte, so the same dump in each supported byte
order has the same identity. Swapped dumps need complete swap units.
Automatic detection requires the standard PI timing word. Images with
other legal PI timing values are outside this command's detection scope.

The default and `--format text` retain the human-readable report. With
`--format json`, a successful inspection writes one `pinch64-cartridge-inspect`
version 1 object to stdout and exits 0. `outcome` is `inspected`: it establishes
readable metadata, not authenticated boot, successful execution or compatibility.
Unknown CIC and save hardware stay explicit. The input remains unchanged and no
save or profile is opened.

| Field | Meaning |
| --- | --- |
| `bytes`, `cartridge_sha256` | Normalized byte count and lowercase SHA-256 of the complete normalized image. |
| `header_entry`, `game_code`, `rom_version` | Raw header entry as `0x` plus eight uppercase hex digits, four game-code bytes as lowercase hex, and the numeric revision byte. |
| `ipl2_checksum_6102`, `ipl2_matches_6102`, `cic` | The checksum and match for the existing 6102/7101 check below; the identified family's name, or `null` when unrecognized. A successful inspection does not require a match. |
| `player_hardware.television`, `television_source` | `ntsc` or `pal`, with basis `default`, `header_destination` or `region_free_declaration`. |
| `player_hardware.save_board` | `null` when unresolved; otherwise `device` (`eeprom`, `sram`, `flashram`), `bytes`, and `source` (`homebrew_declaration`, `header_hint`). A header hint does not verify an exact image revision. `flash_model` is `matsushita_fallback` or `mx29l1100` for FlashRAM and `null` otherwise. `eeprom_mode` is the normal plan's `timed` mode for EEPROM and `null` otherwise. |
| `player_hardware.joybus_clock` | Whether the image selects a Joybus clock. |
| `player_hardware.expansion_pak`, `expansion_use`, `rdram_bytes` | The player's Auto choice, its evidence (`unspecified`, `declared_unused`, `declared_recommended`, `declared_required`, `verified_required`) and resulting memory size. These use the same launch plan as the text report, without a user override. |

Consumers check `format` and `version`, reject unsupported versions and ignore
additional fields within version 1. JSON omits the input path and image contents;
content identities may still be private. Keep reports local unless publication
is appropriate for the input.

Read or decode failure exits 1. In JSON mode stdout then contains the existing
`pinch64-cartridge-startup` version 1 object, with `outcome: error`, zero
`requests_attempted` and stage `read_image` or `boot`. Here `boot` means the image
decoder rejected the input; no guest instructions ran. Local stderr retains the
same detailed error as text mode and can contain a path. Invalid command-line
arguments still use Clap's stderr and exit 2 without a JSON result.

Inspection also computes the six-byte IPL2 checksum over normalized IPL3 bytes
`[0x40,0x1000)`. It compares the result for seed `0x3f` with the
[CIC 6102/7101](https://n64brew.dev/wiki/PIF-NUS#Checksum_Information)
value `a536c0f1d859`. A mismatch means the image fails this particular
bootcode check. Inspection still reports its image identity and metadata.
A following `CIC` line names the supported family whose seed and checksum
match, as listed in the
[IPL3 handoff](ARCHITECTURE.md#cartridge-ipl3-handoff), or `unrecognized`.
Full PIF/CIC handshaking and normal boot require separate qualification.

The remaining lines show the [normal boot choices](ARCHITECTURE.md#supported-cartridge-boot-variants)
even for an unrecognized CIC. Check the television rule, cartridge save
board and Joybus clock. FlashRAM reports its effective model. A Matsushita
fallback means the model is unspecified. A retail header hint survives a
payload edit even though the SHA-256 changes. EEPROM uses Timed writes by
default. `Player default` shows the Auto choice in the standalone player and
libretro with no overrides.
Headless `boot` and `run` still start with 4 MiB unless given
`--expansion-pak`. Inspection opens no saves and reads no player settings.

## Save files from other emulators

```sh
cargo run --locked -p pinch64-headless -- cartridge migrate-save \
  --profile mupen64plus --image game.z64 --save-out game.sav Game.sra
cargo run --locked -p pinch64-headless -- cartridge migrate-save \
  --profile mupen64plus --image game.z64 --with-save game.sav \
  --write-back Game-new.sra Game.sra
cargo test --locked -p pinch64-host --lib save_migration
cargo test --locked -p pinch64-headless --test cartridge_run migrat
```

[M6-18](https://github.com/boburning/pinch64/issues/418) has three
source profiles, each read from its source:

- `mupen64plus`: the `.eep`, `.sra`, `.fla` and `.mpk` files of
  [`mupen64plus-core`](https://github.com/mupen64plus/mupen64plus-core/blob/eb403312affbf1e17ad3338367e9a998b2dc90a0/src/main/main.c#L1118-L1180)
  and frontends built on it.
- `project64`: the `.eep`, `.sra`, `.fla` and `.mpk` files of
  [`Project64-core`](https://github.com/project64/project64/tree/0cb25d1130a5ab4fa0754df2d05ef3a15f8c795c/Source/Project64-core/N64System).
  SRAM and FlashRAM have Mupen64Plus's word order, and a banked SRAM
  board's banks follow each other. Project64 writes only what the game
  wrote, so a file can end early; the conversion reads the rest as
  erased and says so. Each `.mpk` is one Controller Pak, named for its
  controller (`<game>_Cont_<N>.mpk`) and listed as port 1.
- `combined`: the `.srm` of Mupen64Plus-Next and ParaLLEl-N64, which
  Pinch64's libretro core also writes.

The player names the profile. The extension must be one that profile
writes, so a same-length file from another emulator is never guessed.
The command only reads the source. It previews each medium with its byte
order and whether it is erased, the directory state of each Controller Pak,
and uncertainties. With `--image`, it checks the file against the image's
save board: medium, size and, for a 4 Kbit game in a 16 Kbit `.eep`, an
erased rest. `--save-out` and `--pak-out PORT=FILE` create new files only.
`cartridge run` loads them with `--save` and `--port-controller-pak`.
`--write-back FILE` returns Pinch64 progress to the other emulator. It
writes a new copy of the source with `--with-save` (a Pinch64 save for
the image's board) and `--with-pak PORT=FILE` in the source's layout and
byte order, and every other byte unchanged. Without new progress, the
copy equals the source. Mupen64Plus stores SRAM and FlashRAM as
host-order words. The conversion assumes a little-endian host and reports
that assumption.

In the [standalone player](../crates/pinch64-slint/README.md#manage-progress),
open **Game setup…** on Home. **Import cartridge save…** accepts the same
cartridge files (`.eep`, `.sra`, `.fla`, `.srm`, including short Project64
files). Choosing the matching game creates a missing save immediately.
Choosing a `.bps` patch, then its game, imports for the patched game.
Review any replacement before confirming. **Controller Pak files…** →
**Import cards…** copies cards with saves from a four-card `.mpk` or
`.srm` to free slots. In the pause menu open **Game progress…**.
**Export for Mupen64Plus…**, **Export for Project64…** and **Export for
RetroArch…** write new files in each layout with
`save_migration::export`.

Checked with files that another emulator wrote, December 2026, x86_64
Linux: Mupen64Plus 2.5.9 from Ubuntu 24.04 (`libmupen64plus2`
`2.5.9+341+gf82b37bf`, ui-console, HLE RSP). Each game booted with no
input for 1,500 frames in Mupen64Plus and for 1,500 fields in Pinch64.
The converted Mupen64Plus file matched Pinch64's own save byte for byte
for SRAM (Ocarina of Time USA), 4 Kbit EEPROM (Mario Kart 64 USA) and
16 Kbit EEPROM (Banjo-Tooie USA). Writing each converted save back
returned the Mupen64Plus file byte for byte. FlashRAM, Controller Paks
and the combined `.srm` had only authored fixtures in that run: no checked
game wrote FlashRAM without input, and no RetroArch N64 core was run.

Checked with other players' saves published on archive.org (December
2026; the files stay out of the repository). Project64's FlashRAM (WWF No
Mercy USA Rev 1) and SRAM (WrestleMania 2000 USA) converted with
`project64` matched SummerCart64 cartridge dumps of the same saves byte for
byte, and the FlashRAM write-back returned the Project64 file. A Project64
`.mpk` (WCW vs. NWO World Tour) matched the first Controller Pak of a
RetroArch `.srm` of the same save. Ocarina of Time USA saves from
Project64 (`.sra`) and RetroArch (`.srm`) converted with `ZELDAZ` at
`0x3C`, and the game left each unchanged over 600 fields.

For a positive check, run the command above on a local copy of
[`boot/bin/ipl3_compat.z64`](https://github.com/DragonMinded/libdragon/blob/e356bf3f56f7afbf7e5246329562f145965cfdfc/boot/bin/ipl3_compat.z64).
Its SHA-256 is
`f522db2e31a701f82597f399e76d55c9487760d015aff9d90176b463ae39a068`.
The command prints `IPL2 checksum (CIC 6102/7101) a536c0f1d859 (match)`
and `CIC 6102/7101`.
The dev and prod bootcode images at the same revision give the same
checksum. The authored CLI test uses a mismatch and checks byte order,
the first and last IPL3 bytes, and the surrounding header and payload.

The cartridge loader requires the 64-byte header and complete IPL3 area through
offset `0x0fff`. It limits a raw image to the size of the standard physical
ROM aperture `0x10000000–0x1fbfffff`. The recognized PI header signatures and
swap conventions were checked against Mupen64Plus at
`eb403312affbf1e17ad3338367e9a998b2dc90a0` (`src/main/rom.c`).
Header layout and ROM aperture follow the
[N64brew ROM header](https://n64brew.dev/wiki/ROM_Header?oldid=5943) and
[memory map](https://n64brew.dev/wiki/Memory_map?oldid=5763). Inspection
qualifies the raw container shape. CIC, header checksums, boot behavior,
and cartridge hardware selection require separate guest evidence.

`cargo test --locked -p pinch64-core --test peripherals cartridge_bus::` exercises direct
instruction fetch and aligned word loads from the normalized image.
The authored test uses unfetched header/IPL3 bytes and verifies both uncached
kernel aliases, complete-range reads, before-effect exits for unsupported
widths and writes, and snapshot continuation with the same content identity.

`cargo test --locked -p pinch64-core --test rcp sp_local_memory::` runs a cartridge
test that installs CPU instructions in DMEM and calls them through the
uncached mapping. It checks mirror access, IMEM isolation and replay from a
live delay slot. The aperture and access scope follow N64brew
[RSP Interface](https://n64brew.dev/wiki/Reality_Signal_Processor/Interface?oldid=5376)
and [Memory Map](https://n64brew.dev/wiki/Memory_map?oldid=5763). The test
does not run an RSP or PIF program.

The focused `rsp_reference` test runs uploaded ADDIU, BEQ/BNE, LW/SW, NOP and
BREAK microcode under the bounded reference RSP entry. CPU readback checks
the halted PC, status and DMEM results. The observations follow N64brew
[RSP CPU core](https://n64brew.dev/wiki/Reality_Signal_Processor/CPU_Core?oldid=5539)
and the interface above. The branch/BREAK fixture was also exercised through
both pinned paraLLEl-RSP paths. See the [upstream evaluation](DEPENDENCIES.md#rsp-upstream-reuse-evaluation).
The tests cover reference execution on the host with documented expectations.

The `pi_domains` test programs the two timing domains through guest word
transactions and reads the defined fields through a PI mirror. Its first
domain uses the actual normalized ROM header. Expectations follow N64brew
[Parallel Interface](https://n64brew.dev/wiki/Parallel_Interface?oldid=5761)
and [Memory Map](https://n64brew.dev/wiki/Memory_map?oldid=5763).
It covers register behavior and in-memory restore.
