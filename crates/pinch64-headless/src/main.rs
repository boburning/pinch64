// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

mod case;
mod disk;
mod gdb;
mod migrate;
mod result;
mod run;
mod sd_card;
mod symbols;
mod viewer;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use pinch64_core::{
    CARTRIDGE_ROM_MAX_BYTES, CartridgeCic, CartridgeImage, ExecutionExit, Machine, RunReport,
    RunRequest, VirtualAddress,
};
use result::Budgets;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Pinch64 headless foundation.
#[derive(Parser)]
#[command(name = "pinch64", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Diagnostic cases.
    Case {
        #[command(subcommand)]
        action: CaseAction,
    },
    /// Raw cartridge images.
    Cartridge {
        #[command(subcommand)]
        action: Box<CartridgeAction>,
    },
}

/// The 64DD media of `cartridge run`, beside `--disk-drive`.
#[derive(clap::Args)]
struct DriveMediaArgs {
    /// Attach a 64DD holding this 4 MiB IPL ROM beside the cartridge
    /// IMAGE, which still boots and finds the drive.
    #[arg(long, value_name = "IPL", group = "drive")]
    disk_drive_ipl: Option<PathBuf>,
    /// Insert this 64DD disk, an NDD, MAME or D64 image, into the drive. The file is
    /// only read; guest writes stay in the session, across resets.
    #[arg(long, value_name = "IMAGE", requires = "drive")]
    disk: Option<PathBuf>,
    /// Before request N, counted from 0 like script fields, take the disk
    /// out (`none`), even while the guest is using it, or insert a copy of
    /// the disk image FILE into the empty drive. A disk of an image taken
    /// out earlier in the run, from any file of that image, goes back in as
    /// the same disk, with what the guest wrote to it. Changes
    /// for one N apply in the given order, so `N:none` then `N:FILE` swaps
    /// disks. Repeatable; N must be less than --fields. Each change is
    /// reported; a refused change, or one not made by the end, fails the
    /// run. Write a disk named `none` as `./none`.
    #[arg(long, value_name = "N:none|FILE", value_parser = disk::planned_change, requires = "drive")]
    disk_change: Vec<disk::PlannedChange>,
    /// After the run, write the disk in the drive as an NDD image with the
    /// guest's writes applied to this new file, whatever ended the run. An
    /// empty drive at the end fails the run.
    #[arg(long, value_name = "FILE", requires = "drive")]
    disk_out: Option<PathBuf>,
}

/// Observed-code recording options of `cartridge run`.
#[derive(clap::Args)]
struct CodeRecordArgs {
    /// Record the code the CPU fetches into its instruction cache and the
    /// cartridge DMA requests into RDRAM, from boot to the end of the run,
    /// and write them as JSON lines to this new file. Code already cached
    /// at boot and uncached fetches are not recorded.
    #[arg(long, value_name = "FILE")]
    code_record: Option<PathBuf>,
    /// Also track CPU stores from boot and give each recorded line's
    /// words the PC of the store that wrote them. The run stays on the
    /// stepped CPU path, so it is slower.
    #[cfg_attr(
        feature = "native-cpu",
        arg(conflicts_with = "require_native_retirement")
    )]
    #[arg(long, requires = "code_record")]
    code_stores: bool,
    /// With --code-stores, capture execution between two virtual PCs,
    /// START:END in hex with END exclusive, and after the run replay it
    /// on a bare machine from cartridge bytes. The JSON summary reports how
    /// many fetched words written from that range the replay reproduced.
    #[arg(long, value_name = "START:END", requires = "code_stores", value_parser = parse_pc_range)]
    code_replay: Option<std::ops::Range<u32>>,
    /// With --code-stores, write the fetched line versions whose words a
    /// clean --code-replay reproduced or that came unchanged from the
    /// cartridge image (digests, addresses and times) to this file.
    #[arg(long, value_name = "FILE", requires = "code_stores")]
    code_replay_out: Option<PathBuf>,
    /// With --code-record, check this run's fetched lines against a
    /// --code-replay-out file and report the result. A bad file is
    /// rejected; execution never depends on it.
    #[arg(long, value_name = "FILE", requires = "code_record")]
    code_verify: Option<PathBuf>,
    /// Count how often each CPU instruction retired, by virtual PC and
    /// word, and record the instructions that calls went to, from request
    /// --retire-from to the end of the run. Write them as JSON to this new
    /// file. It holds guest code words, so keep one made from a private
    /// game private. Idle-loop laps that the machine passes at once are
    /// not counted; their number is reported apart. All other code runs
    /// on the stepped CPU path, so the run is slower. Excludes
    /// --code-stores, which steps idle laps too, and --snap-station.
    #[cfg_attr(
        feature = "native-cpu",
        arg(conflicts_with = "require_native_retirement")
    )]
    #[arg(long, value_name = "FILE", conflicts_with = "code_stores")]
    retire_record: Option<PathBuf>,
    /// With --retire-record, the first request counted, from 0 like
    /// script fields. It must be less than the request count and a
    /// request this run performs.
    #[arg(
        long,
        value_name = "REQUEST",
        default_value_t = 0,
        requires = "retire_record"
    )]
    retire_from: u32,
}

/// RSP plan preparation options of `cartridge run`.
#[cfg(feature = "native-rsp")]
#[derive(clap::Args)]
struct RspPrepareArgs {
    /// Write the IMEM word sequences of RSP plans compiled on demand that
    /// do not depend on their address to this new private file. The words
    /// are the cartridge's microcode: keep the file private.
    #[arg(long, value_name = "FILE")]
    rsp_spans_out: Option<PathBuf>,
    /// Before the first request, compile RSP plans for the word sequences
    /// in this file from --rsp-spans-out (repeatable). A block with the
    /// same words then uses one instead of compiling. Entries still check
    /// live IMEM. A malformed file prepares nothing and is reported.
    #[arg(long, value_name = "FILE")]
    rsp_prepare: Vec<PathBuf>,
}

#[derive(clap::Args)]
struct InputArgs {
    /// Replay this per-field controller script, in the desktop's
    /// `--input` format, for controllers 1–4. Without either script every request
    /// holds controller 1 at rest and ports 2–4 empty. A script that
    /// names another cartridge or start, or ends before the last
    /// request, is refused. A declared boot must match the Expansion Pak, save,
    /// and controller accessories. It excludes --is-viewer, --sd-card and
    /// --disk-drive-ipl. A cartridge clock starts
    /// at 2000-01-01 unless the boot names one.
    #[arg(long, value_name = "SCRIPT")]
    input: Option<PathBuf>,
    /// Replay a poll-input-v1 script on port one. Advance only on observed
    /// reads. Implies --controller-polls and --input-digest. Refuse
    /// unobservable reads or input changes inside one field request.
    #[arg(long, value_name = "SCRIPT", conflicts_with_all = ["input", "roundtrip_after", "save_out", "pak_out", "until_memory"])]
    poll_input: Option<PathBuf>,
    /// Report the SHA-256 of the controller states supplied to each request.
    #[arg(long)]
    input_digest: bool,
    /// Compare each request's --replay-trace line with this recorded trace,
    /// which must hold exactly requests 0 to --fields - 1. Stop at the
    /// first request that differs and report it. Succeed only when every
    /// request matches.
    #[arg(long, value_name = "TRACE")]
    verify_trace: Option<PathBuf>,
    /// Replay and verify a --movie-out movie: its request count, controller
    /// script and trace rows. Supply the same image, save, controller
    /// accessories, memory choices and rendering, a --pak-change for each
    /// of the movie's `pak` lines at its request, the same 64DD IPL and
    /// boot --disk, and a --disk-change for each `disk` line at its request.
    /// The movie supplies its mouse and Bio Sensors, so no option may put a
    /// Pak in their ports.
    /// Stop at the first request that differs. Succeed only when every request matches, and when the movie
    /// records a halt, the run halts the same way at its end. A movie from
    /// another core build is reported, not refused, unless this build
    /// resolves the image's save board, television or clock differently.
    #[arg(long, value_name = "MOVIE", conflicts_with_all = ["input", "poll_input", "verify_trace"])]
    movie: Option<PathBuf>,
    /// After a run that performs every requested field, or that a guest-side
    /// halt ends, write a new movie file: the core build, rendering, the
    /// resolved cartridge hardware, the controller script with the boot media
    /// identities, each Pak change at the request it took effect, any halt,
    /// and each request's trace row.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["poll_input", "movie", "verify_trace", "roundtrip_after", "until_memory", "until_output", "sd_card", "is_viewer"])]
    movie_out: Option<PathBuf>,
    /// Apply this GameShark cheat file before every field request while the
    /// game has the VI enabled: one
    /// `XXXXXXXX YYYY` code per line, `#` comments. Supported: 80/81 cached
    /// and A0/A1 uncached stores, D0-D3 conditionals, the 50 repeater,
    /// F0/F1 boot-time stores, made once when codes first apply, and
    /// 88/89/A8/A9 stores, made while the GameShark button is held
    /// (--gameshark-press). `cartridge GAME VV` or `cartridge sha256 HEX`
    /// lines before the codes name the revisions the file is for, and the
    /// run refuses any other cartridge.
    /// Any other code, or an address outside installed RDRAM, refuses the
    /// whole file before boot. `--movie-out` records the codes in the movie,
    /// and `--movie` applies the movie's own codes, so it refuses this
    /// option. A --verify-trace trace, like its --input, needs the same
    /// file again. Code-record files do not record cheats, so
    /// --code-verify refuses this option.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["movie", "code_verify"])]
    cheats: Option<PathBuf>,
    /// Apply this BPS patch to the cartridge image before boot. Repeat to
    /// apply several in the given order, each to the previous result. A
    /// patch's source checksum must match the bytes as given or their
    /// canonical z64 order, so a patch for another revision is refused; the
    /// image file is not changed. The run's cartridge SHA-256, which movies,
    /// traces and snapshots bind, is the patched image's.
    #[arg(long = "patch", value_name = "FILE", conflicts_with = "disk_drive")]
    patches: Vec<PathBuf>,
    /// Hold the GameShark button before this field request, so the cheat
    /// file's button codes apply there. Repeat for more requests.
    /// `--movie-out` records the presses and `--movie` replays its own.
    #[arg(
        long = "gameshark-press",
        value_name = "REQUEST",
        requires = "cheats",
        conflicts_with_all = ["movie", "code_verify"]
    )]
    gameshark_presses: Vec<u32>,
}

#[derive(Subcommand)]
enum CartridgeAction {
    /// Report normalized identity, header fields and player hardware choices without booting.
    ///
    /// Automatic byte-order detection supports the standard PI timing signature.
    Inspect {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// Output encoding. Inspection does not boot or authenticate the image.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// Preview a save file from another emulator and convert it for Pinch64.
    ///
    /// The file is only read. With --image, check that its cartridge save
    /// fits the image's save board. --save-out and --pak-out write new files
    /// that `cartridge run` loads with --save and --port-controller-pak.
    /// Exits 1 if any requested file was not written.
    MigrateSave {
        /// The emulator family that wrote the file. Its extension must be
        /// one that family writes; the length alone is never trusted.
        #[arg(long, value_enum)]
        profile: migrate::ProfileArg,
        /// The other emulator's save file.
        source: PathBuf,
        /// The game the save belongs to.
        #[arg(long, value_name = "IMAGE")]
        image: Option<PathBuf>,
        /// Write the cartridge save, converted for the image's board, to
        /// this new file.
        #[arg(long, value_name = "FILE", requires = "image")]
        save_out: Option<PathBuf>,
        /// Write the Controller Pak of controller PORT to this new file.
        #[arg(long, value_name = "PORT=FILE", value_parser = run::port_file)]
        pak_out: Vec<(usize, PathBuf)>,
        /// A Pinch64 cartridge save for the image's board to write back.
        #[arg(long, value_name = "FILE", requires_all = ["image", "write_back"])]
        with_save: Option<PathBuf>,
        /// A Pinch64 Controller Pak to write back for controller PORT.
        #[arg(long, value_name = "PORT=FILE", value_parser = run::port_file, requires = "write_back")]
        with_pak: Vec<(usize, PathBuf)>,
        /// Write a new copy of the source with the --with-save and
        /// --with-pak progress in the other emulator's layout and every
        /// other byte unchanged.
        #[arg(long, value_name = "FILE")]
        write_back: Option<PathBuf>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// Authenticate and execute a bounded cold IPL3 diagnostic.
    ///
    /// With a stop PC, exit 0 only when that PC is reached. Without a stop
    /// PC, exit 0 after running the requested budget. With `--until-output`,
    /// exit 0 only when the text appears. Other stops exit 1.
    Boot {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// IMAGE is a 4 MiB 64DD IPL ROM in big-endian order: boot a console
        /// with the 64DD attached, no cartridge and no disk unless --disk.
        #[arg(long, conflicts_with = "sd_card")]
        disk_drive: bool,
        /// Insert this 64DD disk, an NDD, MAME or D64 image, into the drive.
        #[arg(long, value_name = "IMAGE", requires = "disk_drive")]
        disk: Option<PathBuf>,
        /// Maximum retired instructions, starting at the IPL2 handoff.
        #[arg(long, value_name = "N")]
        instruction_budget: u64,
        /// Stop before executing this 0x-prefixed virtual address.
        #[arg(long, value_name = "PC", value_parser = parse_boot_pc)]
        stop_at: Option<VirtualAddress>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Select the CPU diagnostic engine. Optimized engines fall back to reference.
        #[arg(long, value_enum, default_value_t = BootEngine::Reference)]
        engine: BootEngine,
        /// Attach an IS-Viewer 64 board and report the text the guest sends.
        #[arg(long)]
        is_viewer: bool,
        /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
        #[arg(long)]
        expansion_pak: bool,
        /// Attach a SummerCart64 board with this raw disk image in its SD
        /// slot. The file is only read; guest writes stay in the machine.
        /// The report includes the text the guest sends over its USB port.
        #[arg(long, value_name = "FILE")]
        sd_card: Option<PathBuf>,
        /// After the run, write the SD card image with the guest's writes
        /// applied to this new file. It never replaces the --sd-card file.
        #[arg(long, value_name = "FILE", requires = "sd_card")]
        sd_card_out: Option<PathBuf>,
        /// Stop when this string appears in uninterrupted IS-Viewer output.
        ///
        /// Checked between slices of at most 1,000,000 instructions, so
        /// the run can retire up to one slice past the text.
        #[arg(
            long,
            value_name = "TEXT",
            requires = "is_viewer",
            conflicts_with = "stop_at"
        )]
        until_output: Option<String>,
        /// Name the final PC, and the exception PC after a delivered
        /// exception, from this local big-endian MIPS ELF32. A name is
        /// verified only when the symbol's bytes match guest RDRAM. A
        /// missing or rejected file changes neither the run nor its status.
        #[arg(long, value_name = "ELF")]
        symbols: Option<PathBuf>,
        /// Record up to N retired instruction PCs, named with --symbols;
        /// zero disables tracing. Reference engine only.
        #[arg(long, value_name = "N", default_value_t = 0)]
        trace_budget: usize,
        /// Start the trace after N instructions have retired, for example
        /// a few instructions before a stop seen in an untraced run.
        #[arg(long, value_name = "N")]
        trace_from_retired: Option<u64>,
    },
    /// Run a controller script as a rollback session would, where some
    /// ports' entries arrive late, and report the confirmed timeline.
    ///
    /// Boots the image as `cartridge run` does, with the reference CPU
    /// engine unless a native-cpu build is given --engine native. Each --late port's entry for a request becomes known that many
    /// requests later; until then the session repeats the port's last known
    /// state. When an entry contradicts the state a request ran with, the
    /// session restores the latest in-memory checkpoint at or before that
    /// request and runs the requests again with what it now knows. After
    /// the last request every entry is known and the remaining predictions
    /// are repaired. Each request reports the replay trace line of its last
    /// execution, which a correct session shares with `cartridge run
    /// --replay-trace` on the same script (under --render, replayed fields
    /// lack pictures unless --replay-pictures), and the report adds rollback
    /// counts and host times. Audio, the save and Rumble Pak motor states
    /// are published only from confirmed requests, and so are Controller Pak
    /// bytes, each port's to its own --pak-out. Exits 0 when every request
    /// ran, every prediction was repaired, rerun published requests matched
    /// and every --save-out and --pak-out was written; otherwise 1.
    Rollback {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// Number of VI field requests.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        fields: u32,
        /// A per-field controller script for ports 1–4, in the desktop's
        /// format. Occupancy of a late port must not change.
        #[arg(long, value_name = "FILE")]
        input: PathBuf,
        /// Entries for port PORT (1–4) arrive REQUESTS (1–15) requests late.
        /// Repeat for each late port; other ports are local.
        #[arg(long, value_name = "PORT=REQUESTS", required = true, value_parser = run::rollback::parse_late)]
        late: Vec<(usize, u32)>,
        /// Boot with this file as the cartridge save board's committed bytes.
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        /// After the session, write the save board's bytes as of the last
        /// published request: the last one confirmed together with every
        /// request before it. Fails for an image without a save board.
        #[arg(long, value_name = "FILE")]
        save_out: Option<PathBuf>,
        /// Take a checkpoint only before every Nth request. Fewer
        /// checkpoints make repairs start earlier, so a repair can run
        /// requests whose effects were already published; it checks them.
        #[arg(long, value_name = "N", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=64))]
        checkpoint_every: u32,
        /// Mount a Rumble Pak on port 1, as for `cartridge run`. Its motor
        /// states are published only from confirmed requests.
        #[arg(long)]
        rumble_pak: bool,
        /// Mount a Rumble Pak on port 2, 3 or 4. Repeatable.
        #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4))]
        port_rumble_pak: Vec<u8>,
        /// Mount a copy of an existing 32 KiB Controller Pak on port 1, as
        /// for `cartridge run`. Its bytes are published only from confirmed
        /// requests.
        #[arg(long, value_name = "FILE", conflicts_with = "rumble_pak")]
        controller_pak: Option<PathBuf>,
        /// Mount a copy of an existing Controller Pak on port 2, 3 or 4.
        /// Repeatable.
        #[arg(long, value_name = "PORT=FILE", value_parser = run::extra_port_file)]
        port_controller_pak: Vec<(usize, PathBuf)>,
        /// After the session, write port PORT's Controller Pak as of the
        /// last published request to a new file. Each card goes only to
        /// its own port's file. Repeat once per card; existing files are
        /// never replaced.
        #[arg(long, value_name = "PORT=FILE", value_parser = run::port_file)]
        pak_out: Vec<(usize, PathBuf)>,
        /// Run as a delay-based session instead: apply every port's entries
        /// the greatest --late requests late, so nothing is predicted,
        /// checkpointed or rolled back, at the cost of that much input lag
        /// on every port.
        #[arg(long, conflicts_with = "checkpoint_every")]
        delay: bool,
        /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
        #[arg(long)]
        expansion_pak: bool,
        /// Select the CPU engine. The native engine starts a new timeline
        /// after each restore and keeps only its guarded blocks.
        #[cfg(feature = "native-cpu")]
        #[arg(long, value_enum, default_value_t = FieldEngine::Reference)]
        engine: FieldEngine,
        /// Apply this BPS patch to the cartridge image before boot, as for
        /// `cartridge run`. Repeat to apply several in order.
        #[arg(long = "patch", value_name = "FILE")]
        patches: Vec<PathBuf>,
        /// Write this peer's session contract before the session: what it
        /// boots, which another peer passes to --join.
        #[arg(long, value_name = "FILE")]
        contract_out: Option<PathBuf>,
        /// Compare this peer with the session contract another peer wrote
        /// and refuse to start, naming every difference, unless they agree.
        #[arg(long, value_name = "FILE")]
        join: Option<PathBuf>,
        /// End as a lost connection would: entries after the last request
        /// never arrive, so the session's last predictions are neither
        /// repaired nor published. Exits 0 when every request ran, rerun
        /// published requests matched and every output was written.
        #[arg(long, conflicts_with = "delay")]
        interrupt: bool,
        /// After the session, write the machine as of the last published
        /// request, with this peer's session contract, to FILE.
        #[arg(long, value_name = "FILE")]
        recovery_out: Option<PathBuf>,
        /// Continue a session from its --recovery-out FILE: boot as it did,
        /// refuse unless the contracts agree, restore its state and run
        /// the script from the request after it. --fields counts from the
        /// session's first request.
        #[arg(long, value_name = "FILE")]
        resume: Option<PathBuf>,
        /// Render RDP work and scan out each field with paraLLEl-RDP on the
        /// first usable Vulkan device (requires the `rdp` build feature).
        /// Checkpoints then include the renderer's continuation. A replayed
        /// field publishes every RDP result the guest can observe, and its
        /// scanout keeps later pictures continuous, but nothing waits for
        /// its picture, so its trace line has none.
        #[arg(long)]
        render: bool,
        /// With --render, wait for each replayed field's picture as for a
        /// shown one, so every trace line has its picture.
        #[arg(long, requires = "render")]
        replay_pictures: bool,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
    /// Play a controller script with another Pinch64 over the network.
    ///
    /// Two processes, one with --host and one with --join, each boot their
    /// own copy of the image and exchange only controllers, over an
    /// encrypted link. Each plays the ports that are its own from its own
    /// script; entry N of either script applies at request N plus the
    /// host's --delay on both. Before the first request the two compare
    /// what they booted and stop on any difference. When one ends first,
    /// the other goes on with that player's controllers at rest. The report
    /// has each request's `cartridge run --replay-trace` line, so both
    /// can be compared with a plain run. Requests are not paced to real
    /// time. Exits 0 when every request ran.
    #[cfg(feature = "room")]
    Room(run::room::RoomArgs),
    /// Serve one GDB remote protocol client on the reference machine.
    ///
    /// Boots the image as `cartridge boot` does and waits for one client on
    /// a loopback address. Registers and RAM are read without advancing the
    /// guest. The client can step, continue, set software breakpoints that
    /// the stub keeps (guest memory is never written) and interrupt with
    /// Ctrl-C. A delivered guest exception other than an interrupt stops the
    /// client before the guest's handler runs. Exits 0 when the client
    /// detaches, kills or disconnects.
    Gdb {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// The loopback address and port to listen on, such as
        /// 127.0.0.1:2345. Port 0 picks a free port; the bound address is
        /// printed on stderr.
        #[arg(long, value_name = "ADDRESS")]
        listen: std::net::SocketAddr,
        /// Attach an IS-Viewer 64 board.
        #[arg(long)]
        is_viewer: bool,
        /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
        #[arg(long)]
        expansion_pak: bool,
    },
    /// Boot normally through the host cartridge session and run VI field requests.
    ///
    /// Reports each request's outcome, the guest time in CPU ticks and, with a
    /// renderer, the SHA-256 of the field's scanout as RGB8. Exits 0 when every
    /// request ran without halting (with --until-output: when the text
    /// appeared; with --until-memory: when the bytes matched without a halt),
    /// every requested execution and memory check passed and all requested
    /// --scanout, --save-out and --pak-out files were written; otherwise 1. Reports the save board's
    /// kind and the digests of its committed bytes at boot and at the end.
    Run {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// IMAGE is a 4 MiB 64DD IPL ROM in big-endian order: boot a console
        /// with the 64DD attached, no cartridge and no disk unless --disk.
        #[arg(long, group = "drive", conflicts_with_all = ["save", "save_out", "sd_card"])]
        disk_drive: bool,
        #[command(flatten)]
        drive_media: Box<DriveMediaArgs>,
        /// Number of field requests. A request with a blank VI ends at the
        /// session's field budget and is reported as `no_field`.
        /// Required unless --movie supplies it.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..), required_unless_present = "movie")]
        fields: Option<u32>,
        /// Select the CPU engine used by the cartridge session.
        #[cfg(feature = "native-cpu")]
        #[arg(long, value_enum, default_value_t = FieldEngine::Reference)]
        engine: FieldEngine,
        /// Require generated code to retire guest instructions during this run.
        /// With --cpu-interval, require work after that boundary.
        /// Requires --engine native. Ordinary fallback remains enabled.
        #[cfg(feature = "native-cpu")]
        #[arg(long)]
        require_native_retirement: bool,
        /// Measure native CPU work after N requests. Use demand:N to keep
        /// compiling or stop:N to allow only guarded reuse and fallback.
        /// stop:0 prevents CPU compilation from boot. Requires --engine native
        /// and N < --fields. RSP compilation is independent.
        #[cfg(feature = "native-cpu")]
        #[arg(long, value_name = "POLICY:N", value_parser = run::parse_cpu_interval)]
        cpu_interval: Option<run::CpuInterval>,
        /// Report each request's CPU compilation, retirements and wall time
        /// under `fields[].execution` in JSON output. Times vary between
        /// runs. Requires --engine native.
        #[cfg(feature = "native-cpu")]
        #[arg(long)]
        cpu_requests: bool,
        /// Report RSP host block work and successful CPU-clocked RSP issues.
        #[cfg(feature = "native-rsp")]
        #[arg(long)]
        rsp_block_stats: bool,
        /// Require at least one generated RSP scalar segment call.
        /// Includes --rsp-block-stats without enabling the runtime switch.
        #[cfg(feature = "native-rsp")]
        #[arg(long)]
        require_rsp_segment: bool,
        /// Report each request's RSP plan compilations, compile time and,
        /// after successful --rsp-prepare, prepared plans used under
        /// `fields[].rsp_blocks` in JSON output. Times vary between runs.
        #[cfg(feature = "native-rsp")]
        #[arg(long)]
        rsp_requests: bool,
        /// Run the guest on the fast engine, once its code is in RDRAM. Its
        /// timing is coarser, so guest time, sound and pictures differ from a
        /// run without it. The timing report names the requested profile
        /// and each effective profile with its first request and guest tick.
        /// JSON reports `"engine": "fast"` if it ran the guest at the end.
        /// Movies and code records are of the exact engine.
        #[arg(long, conflicts_with_all = ["movie", "movie_out", "code_record", "retire_record"])]
        #[cfg_attr(feature = "native-cpu", arg(conflicts_with = "engine"))]
        fast: bool,
        /// Render RDP work and scan out each field with paraLLEl-RDP on the
        /// first usable Vulkan device (requires the `rdp` build feature).
        #[arg(long)]
        render: bool,
        /// Complete RDP work without drawing, so that a host without a
        /// Vulkan device runs the guest and the RDP's timing. A guest that
        /// reads back what it drew sees old memory, and there are no
        /// pictures. JSON reports `"draws_discarded": true`. States and
        /// movies have no record of this option, so theirs exclude it.
        /// Diagnostic.
        // A given option that conflicts with --render also lifts every other
        // option's `requires = "render"`, so exclude those options here.
        #[cfg(feature = "rdp")]
        #[arg(long, conflicts_with_all = [
            "render", "movie", "movie_out", "state", "state_out", "roundtrip_after",
            "render_scale", "no_vi_gamma_dither", "rdp_draws", "scanout", "shots", "shot_fields",
            "picture_stats", "route", "route_script_out", "snap_station_out",
        ])]
        discard_draws: bool,
        /// Render at this launch-only scale, 1 (native) or 2. At 2,
        /// progressive scanouts have twice the native width and height and
        /// interlaced ones twice the width; guest memory and every
        /// guest-visible result stay native. Diagnostic.
        #[arg(long, value_name = "N", default_value_t = 1, requires = "render",
              value_parser = clap::value_parser!(u32).range(1..=2))]
        render_scale: u32,
        /// Scan out without the VI's gamma dither noise, as if the game
        /// left VI_CTRL bit 2 clear, so that equal pictures have equal
        /// digests: with the noise, a still gets different pixels at every
        /// field. Display only: with the same input, guest memory and guest
        /// time are those of a run without it. Pictures, and so a route's
        /// distances, differ; a route wait that then matches at another
        /// request changes the input. JSON reports
        /// `"vi_gamma_dither": false`. A movie carries each field's digest
        /// and no record of this option, so --movie and --movie-out exclude
        /// it. Diagnostic.
        #[arg(long, requires = "render", conflicts_with_all = ["movie", "movie_out"])]
        no_vi_gamma_dither: bool,
        /// Count submitted draw commands by color image per request.
        #[arg(long, requires = "render")]
        rdp_draws: bool,
        /// Include a desktop-compatible trace line per request. Hashes the
        /// canonical guest state each time, which can slow down long replays.
        #[arg(long)]
        replay_trace: bool,
        /// Encode and restore the live session after N requests, then
        /// continue the input script. Requires N < --fields. No state file.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        roundtrip_after: Option<u32>,
        /// Report connected Joybus poll counts and first and last replies by port per request.
        #[arg(long)]
        controller_polls: bool,
        /// Count synchronous guest CPU exceptions and show the first per request.
        #[arg(long)]
        cpu_exceptions: bool,
        /// Compare SP writes, AI buffer submission and playback activity per request.
        #[arg(long)]
        ai_activity: bool,
        /// After the last request, report the SHA-256 of this guest physical
        /// range, written PHYSICAL:LENGTH (hexadecimal with 0x, or decimal).
        /// RDRAM is read as devices see it: dirty CPU data-cache lines are
        /// not included. Repeatable.
        #[arg(long, value_name = "PHYSICAL:LENGTH", value_parser = run::parse_memory_range)]
        memory: Vec<run::MemoryRange>,
        /// Write the bytes of the --memory range, the ones its digest
        /// covers, to this new file after the last request. Needs exactly
        /// one --memory. An unobservable range writes no file. The bytes
        /// are guest memory: those of a private game are private.
        #[arg(long, value_name = "FILE", requires = "memory")]
        memory_out: Option<PathBuf>,
        /// Stop after a request observes these 1–64 hexadecimal bytes at the
        /// physical RDRAM address (PHYSICAL:HEX, e.g. 0xc00:00000001).
        /// Reads device-visible bytes, excluding dirty CPU cache lines.
        /// A missing marker, unobservable range or halt fails the run.
        #[arg(long, value_name = "PHYSICAL:HEX", value_parser = run::parse_memory_objective, conflicts_with = "until_output")]
        until_memory: Option<run::MemoryObjective>,
        /// At each VI field start, report VI registers and the digest of
        /// LENGTH physical bytes starting at VI_ORIGIN (0x hex or decimal).
        #[arg(long, value_name = "LENGTH", value_parser = run::parse_length)]
        vi_memory: Option<u32>,
        /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
        #[arg(long)]
        expansion_pak: bool,
        /// Commit EEPROM writes with each SI reply (declared homebrew EEPROM only).
        #[arg(long)]
        buffered_eeprom: bool,
        /// Attach an IS-Viewer 64 board and report the text the guest sends.
        #[arg(long)]
        is_viewer: bool,
        /// Stop after the field request in which uninterrupted IS-Viewer output first
        /// contains this string. The run then succeeds only if it appeared.
        #[arg(long, value_name = "TEXT", requires = "is_viewer")]
        until_output: Option<String>,
        /// Name the final PC, and the first exception the guest took, from
        /// this local big-endian MIPS ELF32. Each name is checked against
        /// guest RDRAM at the end of its field request. A missing or
        /// rejected file changes neither the run nor its status.
        #[arg(long, value_name = "ELF")]
        symbols: Option<PathBuf>,
        /// Write the last scanned-out field as a binary PPM (P6) image whose
        /// pixel bytes are exactly those the field's digest covers.
        #[arg(long, value_name = "FILE", requires = "render")]
        scanout: Option<PathBuf>,
        /// Boot with this file as the cartridge save board's committed bytes.
        /// Its size must match the board, and an image without a recognized
        /// save board refuses it. The file is only read.
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        /// After the last request, write the save board's committed bytes to
        /// this file, whether or not they changed. A diagnostic output, not a
        /// durable save writer. Fails the run for an image without a save
        /// board.
        #[arg(long, value_name = "FILE")]
        save_out: Option<PathBuf>,
        #[command(flatten)]
        states: Box<run::StateOptions>,
        #[command(flatten)]
        pictures: Box<run::PictureOptions>,
        #[command(flatten)]
        routes: Box<run::RouteOptions>,
        #[command(flatten)]
        paks: Box<run::PakOptions>,
        #[command(flatten)]
        voice: Box<run::VoiceOptions>,
        #[command(flatten)]
        mouse: run::MouseOptions,
        /// Attach a SummerCart64 board with this raw disk image in its SD
        /// slot. The file is only read; guest writes stay in the session,
        /// across resets. The report includes the text the guest sends over
        /// its USB port. A script that declares a start excludes it.
        #[arg(long, value_name = "FILE")]
        sd_card: Option<PathBuf>,
        /// After the run, write the SD card image with the guest's writes
        /// applied to this new file, whatever ended the run.
        #[arg(long, value_name = "FILE", requires = "sd_card")]
        sd_card_out: Option<PathBuf>,
        #[command(flatten)]
        code: Box<CodeRecordArgs>,
        #[command(flatten)]
        inputs: Box<InputArgs>,
        #[cfg(feature = "native-rsp")]
        #[command(flatten)]
        rsp: Box<RspPrepareArgs>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
    },
}

#[derive(Subcommand)]
enum CaseAction {
    /// Run case manifests and compare their declared observations.
    ///
    /// Exits 0 only when at least one case passed and every other case was
    /// explicitly skipped; any fail, unsupported, timed_out or error exits 1.
    Run {
        /// `pinch64-case` manifest files.
        #[arg(required = true)]
        manifests: Vec<PathBuf>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Override each case's instruction budget (retired instructions).
        #[arg(long, value_name = "N")]
        instruction_budget: Option<u64>,
        /// Record up to N retired instruction PCs per case; zero disables tracing.
        #[arg(long, value_name = "N", default_value_t = 0)]
        trace_budget: usize,
        /// Start the trace after N instructions have retired. Earlier PCs are omitted.
        #[arg(long, value_name = "N", requires = "trace_budget")]
        trace_from_retired: Option<u64>,
        /// Skip cases with this id. Skips are reported and establish nothing.
        #[arg(long, value_name = "CASE_ID")]
        skip: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum StartupStage {
    OutputPaths,
    ReadImage,
    ReadSave,
    ReadPak,
    Boot,
    Input,
    Contract,
    Renderer,
    Resume,
    #[cfg(feature = "room")]
    Room,
}

impl Format {
    // Preserve the original error for local stderr. Never embed paths, script
    // contents or driver messages in the machine-readable result.
    fn startup_failure(self, stage: StartupStage) {
        if let Some(report) = self.startup_report(stage) {
            println!("{report}");
        }
    }

    fn startup_report(self, stage: StartupStage) -> Option<serde_json::Value> {
        matches!(self, Format::Json).then(|| {
            let outcome = if matches!(stage, StartupStage::Renderer) && !cfg!(feature = "rdp") {
                result::Outcome::Unsupported
            } else {
                result::Outcome::Error
            };
            serde_json::json!({
                "format": "pinch64-cartridge-startup",
                "version": 1,
                "outcome": outcome,
                "stage": stage,
                "requests_attempted": 0,
            })
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum BootEngine {
    Reference,
    IntegerIr,
    #[cfg(feature = "native-cpu")]
    Native,
}

#[cfg(feature = "native-cpu")]
#[derive(Clone, Copy, ValueEnum)]
enum FieldEngine {
    Reference,
    Native,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Some(Command::Case {
            action:
                CaseAction::Run {
                    manifests,
                    format,
                    instruction_budget,
                    trace_budget,
                    trace_from_retired,
                    skip,
                },
        }) => {
            if trace_from_retired.is_some() && trace_budget == 0 {
                Cli::command()
                    .error(
                        clap::error::ErrorKind::ValueValidation,
                        "--trace-from-retired requires a positive --trace-budget",
                    )
                    .exit();
            }
            let budgets = Budgets {
                instructions: instruction_budget,
                trace_entries: trace_budget,
                trace_from_retired,
            };
            run_cases(manifests, format, budgets, skip)
        }
        Some(Command::Cartridge { action }) => {
            let result = match *action {
                CartridgeAction::Inspect { image, format } => {
                    inspect_cartridge(&image, format).map(|()| ExitCode::SUCCESS)
                }
                CartridgeAction::MigrateSave {
                    profile,
                    source,
                    image,
                    save_out,
                    pak_out,
                    with_save,
                    with_pak,
                    write_back,
                    format,
                } => migrate::migrate(&migrate::Request {
                    profile: profile.into(),
                    source: &source,
                    image: image.as_deref(),
                    save_out: save_out.as_deref(),
                    pak_out: &pak_out,
                    with_save: with_save.as_deref(),
                    with_paks: &with_pak,
                    write_back: write_back.as_deref(),
                    format,
                }),
                CartridgeAction::Boot {
                    image,
                    disk_drive,
                    disk,
                    instruction_budget,
                    stop_at,
                    format,
                    engine,
                    is_viewer,
                    expansion_pak,
                    sd_card,
                    sd_card_out,
                    until_output,
                    symbols,
                    trace_budget,
                    trace_from_retired,
                } => {
                    if trace_from_retired.is_some() && trace_budget == 0 {
                        Cli::command()
                            .error(
                                clap::error::ErrorKind::MissingRequiredArgument,
                                "--trace-from-retired requires a positive --trace-budget",
                            )
                            .exit();
                    }
                    if trace_budget > 0 && !matches!(engine, BootEngine::Reference) {
                        Cli::command()
                            .error(
                                clap::error::ErrorKind::ArgumentConflict,
                                "--trace-budget requires --engine reference",
                            )
                            .exit();
                    }
                    boot_cartridge(
                        &image,
                        BootLimits {
                            instruction_budget,
                            stop_at,
                            until_output,
                            trace_budget,
                            trace_from_retired: trace_from_retired.unwrap_or(0),
                        },
                        format,
                        engine,
                        BootBoard {
                            disk_drive,
                            disk,
                            is_viewer,
                            expansion_pak,
                            sd_card,
                            sd_card_out,
                        },
                        symbols.as_deref(),
                    )
                }
                CartridgeAction::Rollback {
                    image,
                    fields,
                    input,
                    late,
                    save,
                    save_out,
                    checkpoint_every,
                    rumble_pak,
                    port_rumble_pak,
                    controller_pak,
                    port_controller_pak,
                    pak_out,
                    delay,
                    expansion_pak,
                    #[cfg(feature = "native-cpu")]
                    engine,
                    patches,
                    contract_out,
                    join,
                    interrupt,
                    recovery_out,
                    resume,
                    render,
                    replay_pictures,
                    format,
                } => run::rollback::run(&run::rollback::RollbackOptions {
                    image: &image,
                    fields,
                    input: &input,
                    late: &late,
                    save: save.as_deref(),
                    save_out: save_out.as_deref(),
                    checkpoint_every,
                    rumble_paks: &rumble_pak
                        .then_some(0)
                        .into_iter()
                        .chain(port_rumble_pak.iter().map(|&port| usize::from(port - 1)))
                        .collect::<Vec<_>>(),
                    controller_paks: &controller_pak
                        .map(|path| (0, path))
                        .into_iter()
                        .chain(port_controller_pak)
                        .collect::<Vec<_>>(),
                    pak_out: &pak_out,
                    delay,
                    expansion_pak,
                    #[cfg(feature = "native-cpu")]
                    native_cpu: matches!(engine, FieldEngine::Native),
                    #[cfg(not(feature = "native-cpu"))]
                    native_cpu: false,
                    patches: &patches,
                    contract_out: contract_out.as_deref(),
                    join: join.as_deref(),
                    interrupt,
                    recovery_out: recovery_out.as_deref(),
                    resume: resume.as_deref(),
                    render,
                    replay_pictures,
                    format,
                }),
                #[cfg(feature = "room")]
                CartridgeAction::Room(args) => run::room::run(&args),
                CartridgeAction::Gdb {
                    image,
                    listen,
                    is_viewer,
                    expansion_pak,
                } => gdb_cartridge(&image, listen, is_viewer, expansion_pak),
                #[cfg(feature = "native-cpu")]
                CartridgeAction::Run {
                    engine: FieldEngine::Reference,
                    cpu_interval: Some(_),
                    ..
                } => Cli::command()
                    .error(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--cpu-interval requires --engine native",
                    )
                    .exit(),
                #[cfg(feature = "native-cpu")]
                CartridgeAction::Run {
                    engine: FieldEngine::Reference,
                    cpu_requests: true,
                    ..
                } => Cli::command()
                    .error(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--cpu-requests requires --engine native",
                    )
                    .exit(),
                #[cfg(feature = "native-cpu")]
                CartridgeAction::Run {
                    engine: FieldEngine::Reference,
                    require_native_retirement: true,
                    ..
                } => Cli::command()
                    .error(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--require-native-retirement requires --engine native",
                    )
                    .exit(),
                CartridgeAction::Run {
                    ref memory,
                    memory_out: Some(_),
                    ..
                } if memory.len() != 1 => Cli::command()
                    .error(
                        clap::error::ErrorKind::ArgumentConflict,
                        "--memory-out requires exactly one --memory",
                    )
                    .exit(),
                CartridgeAction::Run {
                    image,
                    disk_drive,
                    drive_media,
                    fields,
                    #[cfg(feature = "native-cpu")]
                    engine,
                    #[cfg(feature = "native-cpu")]
                    require_native_retirement,
                    #[cfg(feature = "native-cpu")]
                    cpu_interval,
                    #[cfg(feature = "native-cpu")]
                    cpu_requests,
                    #[cfg(feature = "native-rsp")]
                    rsp_block_stats,
                    #[cfg(feature = "native-rsp")]
                    require_rsp_segment,
                    #[cfg(feature = "native-rsp")]
                    rsp_requests,
                    #[cfg(feature = "native-rsp")]
                    rsp,
                    render,
                    render_scale,
                    #[cfg(feature = "rdp")]
                    discard_draws,
                    no_vi_gamma_dither,
                    fast,
                    rdp_draws,
                    replay_trace,
                    roundtrip_after,
                    controller_polls,
                    cpu_exceptions,
                    ai_activity,
                    memory,
                    memory_out,
                    until_memory,
                    vi_memory,
                    scanout,
                    save,
                    save_out,
                    states,
                    pictures,
                    routes,
                    paks,
                    voice,
                    mouse,
                    expansion_pak,
                    buffered_eeprom,
                    is_viewer,
                    until_output,
                    symbols,
                    inputs,
                    sd_card,
                    sd_card_out,
                    code,
                    format,
                } => run::run(&run::RunOptions {
                    image: &image,
                    disk_drive,
                    disk_drive_ipl: drive_media.disk_drive_ipl.as_deref(),
                    disk: drive_media.disk.as_deref(),
                    disk_out: drive_media.disk_out.as_deref(),
                    disk_changes: &drive_media.disk_change,
                    fields,
                    #[cfg(feature = "native-cpu")]
                    native_cpu: matches!(engine, FieldEngine::Native),
                    #[cfg(feature = "native-cpu")]
                    require_native_retirement,
                    #[cfg(feature = "native-cpu")]
                    cpu_interval,
                    #[cfg(feature = "native-cpu")]
                    cpu_requests,
                    #[cfg(feature = "native-rsp")]
                    rsp_block_stats,
                    #[cfg(feature = "native-rsp")]
                    require_rsp_segment,
                    #[cfg(feature = "native-rsp")]
                    rsp_requests,
                    #[cfg(feature = "native-rsp")]
                    rsp_spans_out: rsp.rsp_spans_out.as_deref(),
                    #[cfg(feature = "native-rsp")]
                    rsp_prepare: &rsp.rsp_prepare,
                    render,
                    render_scale,
                    #[cfg(feature = "rdp")]
                    discard_draws,
                    vi_gamma_dither: !no_vi_gamma_dither,
                    fast,
                    rdp_draws,
                    replay_trace,
                    roundtrip_after,
                    controller_polls: controller_polls || inputs.poll_input.is_some(),
                    cpu_exceptions,
                    ai_activity,
                    memory: &memory,
                    memory_out: memory_out.as_deref(),
                    until_memory: until_memory.as_ref(),
                    vi_memory,
                    scanout: scanout.as_ref(),
                    states: &states,
                    pictures: &pictures,
                    routes: &routes,
                    save: save.as_deref(),
                    save_out: save_out.as_deref(),
                    paks: &paks,
                    voice: &voice,
                    mouse: &mouse,
                    hardware: pinch64_host::LaunchHardware {
                        expansion_pak,
                        is_viewer,
                        eeprom_mode: if buffered_eeprom {
                            pinch64_core::EepromMode::Buffered
                        } else {
                            pinch64_core::EepromMode::Timed
                        },
                    },
                    until_output: until_output.as_deref(),
                    symbols: symbols.as_deref(),
                    input: inputs.input.as_deref(),
                    poll_input: inputs.poll_input.as_deref(),
                    input_digest: inputs.input_digest || inputs.poll_input.is_some(),
                    verify_trace: inputs.verify_trace.as_deref(),
                    movie: inputs.movie.as_deref(),
                    movie_out: inputs.movie_out.as_deref(),
                    cheats: inputs.cheats.as_deref(),
                    patches: &inputs.patches,
                    gameshark_presses: &inputs.gameshark_presses,
                    sd_card: sd_card.as_deref(),
                    sd_card_out: sd_card_out.as_deref(),
                    code_record: code.code_record.as_deref(),
                    code_stores: code.code_stores,
                    code_replay: code.code_replay.clone(),
                    code_replay_out: code.code_replay_out.as_deref(),
                    code_verify: code.code_verify.as_deref(),
                    retire_record: code.retire_record.as_deref(),
                    retire_from: code.retire_from,
                    format,
                }),
            };
            match result {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        None => {
            let _ = Cli::command().print_help();
            ExitCode::SUCCESS
        }
    }
}

#[cfg(feature = "native-cpu")]
fn report_publication_failure(native: Option<&pinch64_core::NativeCpu>) {
    if let Some(reason) = native.and_then(pinch64_core::NativeCpu::publication_failure) {
        eprintln!("native CPU compilation stopped after code publication failed ({reason})");
    }
}

pub(crate) fn read_disk_image(
    path: &Path,
    format: Format,
) -> Result<pinch64_core::DiskImage, String> {
    let bytes = case::read_bounded(
        path,
        pinch64_core::DISK_DUMP_MAX_BYTES as u64,
        "64DD disk image",
    )
    .inspect_err(|_| format.startup_failure(StartupStage::ReadImage))
    .map_err(|error| error.to_string())?;
    pinch64_core::DiskImage::from_dump(&bytes)
        .inspect_err(|_| format.startup_failure(StartupStage::Boot))
        .map_err(|error| format!("64DD disk {}: {error}", path.display()))
}

pub(crate) fn read_disk_drive_ipl(
    path: &Path,
    format: Format,
) -> Result<pinch64_core::DiskDriveIpl, String> {
    let bytes = case::read_bounded(path, pinch64_core::DISK_DRIVE_IPL_BYTES as u64, "64DD IPL")
        .inspect_err(|_| format.startup_failure(StartupStage::ReadImage))
        .map_err(|error| error.to_string())?;
    pinch64_core::DiskDriveIpl::new(bytes.into())
        .inspect_err(|_| format.startup_failure(StartupStage::Boot))
        .map_err(|error| format!("64DD IPL {}: {error}", path.display()))
}

fn read_cartridge(path: &Path, format: Format) -> Result<CartridgeImage, String> {
    let bytes = case::read_bounded(path, CARTRIDGE_ROM_MAX_BYTES as u64, "cartridge image")
        .inspect_err(|_| format.startup_failure(StartupStage::ReadImage))
        .map_err(|error| error.to_string())?;
    CartridgeImage::from_bytes(bytes)
        .inspect_err(|_| format.startup_failure(StartupStage::Boot))
        .map_err(|error| format!("cartridge image {}: {error}", path.display()))
}

fn inspect_cartridge(path: &Path, format: Format) -> Result<(), String> {
    let image = read_cartridge(path, format)?;
    let header = image.header();
    let checksum = image.ipl2_checksum(CartridgeCic::Nus6102.seed());
    let checksum_matches = checksum == CartridgeCic::Nus6102.checksum();
    let cic = CartridgeCic::identify(&image);
    let plan = pinch64_host::LaunchHardware::for_play(&image, None, false);
    if matches!(format, Format::Json) {
        use pinch64_core::{BootTelevision, EepromMode, FlashModel, SaveDevice, SaveSource};
        use pinch64_host::ExpansionPakUse;

        let save_board = plan.save_board.map(|board| {
            let (device, flash_model) = match board.device {
                SaveDevice::Eeprom => ("eeprom", None),
                SaveDevice::Sram => ("sram", None),
                SaveDevice::FlashRam(FlashModel::Matsushita) => {
                    ("flashram", Some("matsushita_fallback"))
                }
                SaveDevice::FlashRam(FlashModel::Mx29l1100) => ("flashram", Some("mx29l1100")),
            };
            serde_json::json!({
                "device": device,
                "bytes": board.bytes,
                "source": match board.source {
                    SaveSource::Homebrew => "homebrew_declaration",
                    SaveSource::HeaderHint => "header_hint",
                },
                "flash_model": flash_model,
                "eeprom_mode": matches!(board.device, SaveDevice::Eeprom).then_some(
                    match plan.hardware.eeprom_mode {
                        EepromMode::Timed => "timed",
                        EepromMode::Buffered => "buffered",
                    },
                ),
            })
        });
        let report = serde_json::json!({
            "format": "pinch64-cartridge-inspect",
            "version": 1,
            "outcome": "inspected",
            "bytes": image.bytes().len(),
            "cartridge_sha256": result::lower_hex(&image.sha256()),
            "header_entry": result::hex32(header.entry_word),
            "game_code": result::lower_hex(&header.game_code),
            "rom_version": header.version,
            "ipl2_checksum_6102": result::lower_hex(&checksum),
            "ipl2_matches_6102": checksum_matches,
            "cic": cic.map(CartridgeCic::name),
            "player_hardware": {
                "television": if plan.television.is_pal() { "pal" } else { "ntsc" },
                "television_source": match plan.television {
                    BootTelevision::PalDestination => "header_destination",
                    BootTelevision::NtscDefault => "default",
                    BootTelevision::NtscRegionFree => "region_free_declaration",
                },
                "save_board": save_board,
                "joybus_clock": plan.joybus_clock,
                "expansion_pak": plan.hardware.expansion_pak,
                "expansion_use": match plan.expansion_use {
                    ExpansionPakUse::Unspecified => "unspecified",
                    ExpansionPakUse::Unused => "declared_unused",
                    ExpansionPakUse::Recommended => "declared_recommended",
                    ExpansionPakUse::Required => "declared_required",
                    ExpansionPakUse::VerifiedRequired => "verified_required",
                },
                "rdram_bytes": if plan.hardware.expansion_pak { 8 << 20 } else { 4 << 20 },
            },
        });
        println!("{report}");
        return Ok(());
    }
    println!("Bytes {}", image.bytes().len());
    println!("SHA-256 {}", result::lower_hex(&image.sha256()));
    println!("Header entry {}", result::hex32(header.entry_word));
    println!("Game code {}", result::lower_hex(&header.game_code));
    println!("Version {}", header.version);
    let check = if checksum_matches {
        "match"
    } else {
        "mismatch"
    };
    println!(
        "IPL2 checksum (CIC 6102/7101) {} ({check})",
        result::lower_hex(&checksum)
    );
    match cic {
        Some(cic) => println!("CIC {}", cic.name()),
        None => println!("CIC unrecognized"),
    }
    println!("Television {}", plan.television_description());
    println!("Cartridge save board {}", plan.save_board_description());
    println!(
        "Joybus clock {}",
        if plan.joybus_clock {
            "selected by header"
        } else {
            "none selected"
        }
    );
    println!("Player default {}", plan.memory_description());
    Ok(())
}

fn gdb_cartridge(
    path: &Path,
    listen: std::net::SocketAddr,
    is_viewer: bool,
    expansion_pak: bool,
) -> Result<ExitCode, String> {
    let image = read_cartridge(path, Format::Text)?;
    let mut machine = Machine::start_cartridge_ipl3(image)
        .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    if expansion_pak {
        machine
            .install_expansion_pak()
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    }
    if is_viewer {
        machine
            .attach_is_viewer()
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    }
    gdb::serve(machine, listen)
}

fn parse_boot_pc(text: &str) -> Result<VirtualAddress, String> {
    case::parse_hex(text, 16)
        .map(VirtualAddress)
        .ok_or_else(|| String::from("expected a 0x-prefixed 64-bit virtual address"))
}

struct BootLimits {
    instruction_budget: u64,
    stop_at: Option<VirtualAddress>,
    until_output: Option<String>,
    trace_budget: usize,
    trace_from_retired: u64,
}

struct BootBoard {
    disk_drive: bool,
    disk: Option<PathBuf>,
    is_viewer: bool,
    expansion_pak: bool,
    sd_card: Option<PathBuf>,
    sd_card_out: Option<PathBuf>,
}

const OUTPUT_CHECK_SLICE: u64 = 1_000_000;

fn boot_cartridge(
    path: &Path,
    limits: BootLimits,
    format: Format,
    engine: BootEngine,
    board: BootBoard,
    symbols: Option<&Path>,
) -> Result<ExitCode, String> {
    // Read before running, so the report states the file the run used.
    let symbols = symbols.map(symbols::read);
    let BootBoard {
        disk_drive,
        disk,
        is_viewer,
        expansion_pak,
        sd_card,
        sd_card_out,
    } = board;
    let (cartridge_sha256, mut machine) = if disk_drive {
        let ipl = read_disk_drive_ipl(path, format)?;
        let disk = disk
            .map(|disk| read_disk_image(&disk, format))
            .transpose()?;
        // The disk names the game; without one, the IPL names the console.
        let sha256 = result::lower_hex(&disk.as_ref().map_or(ipl.sha256(), |disk| disk.sha256()));
        let mut machine = Machine::start_disk_drive_ipl3(ipl, None)
            .inspect_err(|_| format.startup_failure(StartupStage::Boot))
            .map_err(|error| format!("64DD IPL {}: {error}", path.display()))?;
        if let Some(disk) = disk {
            assert!(machine.insert_disk(disk), "a fresh drive is empty");
        }
        (sha256, machine)
    } else {
        let image = read_cartridge(path, format)?;
        let sha256 = result::lower_hex(&image.sha256());
        let machine = Machine::start_cartridge_ipl3(image)
            .inspect_err(|_| format.startup_failure(StartupStage::Boot))
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
        (sha256, machine)
    };
    if expansion_pak {
        machine
            .install_expansion_pak()
            .inspect_err(|_| format.startup_failure(StartupStage::Boot))
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    }
    if is_viewer {
        machine
            .attach_is_viewer()
            .inspect_err(|_| format.startup_failure(StartupStage::Boot))
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    }
    if let Some(card_path) = &sd_card {
        let card = sd_card::read(card_path)
            .inspect_err(|_| format.startup_failure(StartupStage::ReadImage))?;
        machine
            .attach_sc64(Some(card))
            .inspect_err(|_| format.startup_failure(StartupStage::Boot))
            .map_err(|error| format!("cartridge image {}: {error}", path.display()))?;
    }
    if let Some(out) = &sd_card_out {
        // Refuse before running; the write itself also refuses to replace.
        if sd_card
            .as_deref()
            .is_some_and(|card| sd_card::same_file(card, out))
        {
            format.startup_failure(StartupStage::OutputPaths);
            return Err(format!(
                "SD card output {} is the input image; choose a new file",
                out.display()
            ));
        }
        // create_new also refuses a dangling link at the destination.
        if out.symlink_metadata().is_ok() {
            format.startup_failure(StartupStage::OutputPaths);
            return Err(format!(
                "SD card output {} already exists; choose a new file",
                out.display()
            ));
        }
    }
    let slice = if limits.until_output.is_some() {
        OUTPUT_CHECK_SLICE
    } else {
        u64::MAX
    };
    let mut report = RunReport {
        exit: ExecutionExit::BudgetExhausted,
        retired: 0,
    };
    let mut ir_retired = matches!(engine, BootEngine::IntegerIr).then_some(0);
    #[cfg(feature = "native-cpu")]
    let mut native = matches!(engine, BootEngine::Native).then(pinch64_core::NativeCpu::default);
    let mut output = viewer::Transcript::default();
    let mut found_output;
    let mut usb = sd_card::UsbLog::default();
    // Output is drained and checked where an untraced run's slice ends, so
    // tracing leaves the stop where it was.
    let mut check_at = slice;
    // (instructions retired before it, PC) for each traced instruction.
    let mut trace: Vec<(u64, VirtualAddress)> = Vec::new();
    // Always issue one request so that a zero budget still checks the stop PC.
    loop {
        // Step one instruction at a time only while recording; the prefix
        // before the trace runs in bulk.
        let recording =
            report.retired >= limits.trace_from_retired && trace.len() < limits.trace_budget;
        let step_limit = if recording {
            1
        } else if trace.len() < limits.trace_budget {
            limits.trace_from_retired - report.retired
        } else {
            slice
        };
        let before = recording.then(|| (report.retired, machine.observe_cpu().pc));
        let request = RunRequest {
            stop_at: limits.stop_at,
            instruction_budget: (limits.instruction_budget - report.retired)
                .min(check_at - report.retired)
                .min(step_limit),
            event_at: None,
        };
        let step = match engine {
            BootEngine::Reference => machine.run(request),
            BootEngine::IntegerIr => {
                let execution = machine.run_integer_ir(request);
                *ir_retired.as_mut().expect("integer IR count") += execution.ir_retired;
                execution.run
            }
            #[cfg(feature = "native-cpu")]
            BootEngine::Native => {
                machine.run_native(request, native.as_mut().expect("native engine"))
            }
        };
        if let Some(entry) = before
            && step.retired == 1
        {
            trace.push(entry);
        }
        report.retired += step.retired;
        report.exit = step.exit;
        let ended = step.exit != ExecutionExit::BudgetExhausted
            || report.retired >= limits.instruction_budget;
        if !ended && report.retired < check_at {
            continue;
        }
        check_at = report.retired.saturating_add(slice);
        found_output = output.append(
            machine.take_is_viewer_output(),
            limits.until_output.as_deref(),
        );
        usb.append(machine.take_sc64_usb_output());
        if found_output || ended {
            break;
        }
    }
    #[cfg(feature = "native-cpu")]
    report_publication_failure(native.as_ref());
    let sd_card_report = sd_card
        .as_ref()
        .map(|_| sd_card::report(&machine, sd_card_out.as_deref(), usb));
    let stop_at = limits.stop_at;
    let pc = result::hex64(machine.observe_cpu().pc.0);
    let state_digest = result::lower_hex(&machine.state_digest());
    let (stop_reason, stop_detail) = result::stop_reason(report.exit);
    let names = symbols.as_ref().map(|symbols| {
        symbols.as_ref().map(|symbols| {
            let mut names = vec![("pc", symbols.lookup(&machine, machine.observe_cpu().pc))];
            if result::delivered_exception(report.exit) {
                let registers = machine
                    .exception_registers()
                    .expect("an exception needs CP0");
                names.push(("epc", symbols.lookup(&machine, registers.epc)));
            }
            (symbols.sha256(), names, symbols.code(&machine))
        })
    });
    let symbols = symbols.as_ref().and_then(|symbols| symbols.as_ref().ok());
    let trace: Vec<_> = trace
        .into_iter()
        .map(|(retired, pc)| {
            let name = symbols.map(|symbols| symbols.lookup(&machine, pc));
            (retired, result::hex64(pc.0), name)
        })
        .collect();
    match format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            println!("PC {pc}");
            println!("Retired {}", report.retired);
            println!("Stop {stop_reason}");
            if let Some(detail) = stop_detail {
                println!("{detail}");
            }
            println!("State digest {state_digest}");
            match &names {
                Some(Ok((sha256, names, code))) => {
                    println!("Symbols SHA-256 {sha256}");
                    for (what, name) in names {
                        println!(
                            "Symbol {} {} {}",
                            what.to_uppercase(),
                            name.address,
                            name.text()
                        );
                    }
                    println!("Symbol code {}", code.text());
                }
                Some(Err(why)) => println!("Symbols rejected: {why}"),
                None => {}
            }
            for (retired, pc, name) in &trace {
                match name {
                    Some(name) => println!("Trace {retired} {pc} {}", name.text()),
                    None => println!("Trace {retired} {pc}"),
                }
            }
            if let Some(ir_retired) = ir_retired {
                println!("Engine integer-ir");
                println!("IR retired {ir_retired}");
                println!("Reference fallback retired {}", report.retired - ir_retired);
            }
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                println!("Engine native: {:?}", cpu.stats());
            }
            if let Some(card) = &sd_card_report {
                card.print();
            }
            if is_viewer {
                println!("IS-Viewer bytes {}", output.bytes.len());
                println!("IS-Viewer dropped {}", output.dropped);
                if limits.until_output.is_some() {
                    println!("Output found {found_output}");
                }
                println!("--- IS-Viewer output ---");
                print!("{}", String::from_utf8_lossy(&output.bytes));
            }
        }
        Format::Json => {
            let mut json = serde_json::json!({
                "cartridge_sha256": cartridge_sha256,
                "pc": pc,
                "retired": report.retired,
                "stop_reason": stop_reason,
                "stop_detail": stop_detail,
                "state_digest": state_digest,
            });
            match &names {
                Some(Ok((sha256, names, code))) => {
                    json["symbols"] = serde_json::json!({ "sha256": sha256, "code": code });
                    for (what, name) in names {
                        json["symbols"][*what] = serde_json::to_value(name).expect("serializable");
                    }
                }
                Some(Err(why)) => json["symbols"] = serde_json::json!({ "rejected": why }),
                None => {}
            }
            if limits.trace_budget > 0 {
                json["trace"] = trace
                    .iter()
                    .map(|(retired, pc, name)| {
                        let mut entry = serde_json::json!({ "retired": retired, "pc": pc });
                        if let Some(name) = name {
                            entry["symbol"] = serde_json::to_value(name).expect("serializable");
                        }
                        entry
                    })
                    .collect();
            }
            if let Some(ir_retired) = ir_retired {
                json["execution"] = serde_json::json!({
                    "engine": "integer-ir",
                    "ir_retired": ir_retired,
                    "reference_retired": report.retired - ir_retired,
                });
            }
            #[cfg(feature = "native-cpu")]
            if let Some(cpu) = &native {
                json["execution"] = result::native_execution(cpu.stats());
            }
            if let Some(card) = &sd_card_report {
                json["sd_card"] = card.json();
            }
            if is_viewer {
                json["is_viewer"] = serde_json::json!({
                    "output": String::from_utf8_lossy(&output.bytes),
                    "bytes": output.bytes.len(),
                    "dropped": output.dropped,
                });
                if limits.until_output.is_some() {
                    json["is_viewer"]["output_found"] = found_output.into();
                }
            }
            println!("{json}");
        }
    }
    if let Some(error) = sd_card_report.and_then(sd_card::Report::export_error) {
        return Err(error);
    }
    let completed = match report.exit {
        _ if limits.until_output.is_some() => found_output,
        ExecutionExit::ReachedPc => true,
        ExecutionExit::BudgetExhausted => stop_at.is_none(),
        _ => false,
    };
    Ok(if completed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn run_cases(
    manifests: Vec<PathBuf>,
    format: Format,
    budgets: Budgets,
    skip: Vec<String>,
) -> ExitCode {
    let results = manifests
        .iter()
        .map(|manifest| result::run_case(manifest, budgets, &skip))
        .collect();
    let report = result::report(results);
    match format {
        Format::Text => print!("{}", report.to_text()),
        Format::Json => println!("{}", report.to_json()),
    }
    if report.succeeded() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `START:END`, two hex PCs with or without `0x`, START before END.
fn parse_pc_range(text: &str) -> Result<std::ops::Range<u32>, String> {
    let (start, end) = text.split_once(':').ok_or("expected START:END")?;
    let parse = |part: &str| {
        let digits = part.strip_prefix("0x").unwrap_or(part);
        u32::from_str_radix(digits, 16).map_err(|error| format!("{part}: {error}"))
    };
    let (start, end) = (parse(start)?, parse(end)?);
    if start >= end {
        return Err("START must be below END".into());
    }
    Ok(start..end)
}
