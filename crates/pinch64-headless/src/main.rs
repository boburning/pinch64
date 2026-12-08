// SPDX-License-Identifier: GPL-3.0-or-later

mod case;
mod result;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use pinch64_core::{
    CARTRIDGE_ROM_MAX_BYTES, CartridgeImage, ExecutionExit, IsViewerOutput, Machine, RunReport,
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
        action: CartridgeAction,
    },
}

#[derive(Subcommand)]
enum CartridgeAction {
    /// Validate the dump format and report normalized identity and raw header fields.
    ///
    /// Automatic byte-order detection supports the standard PI timing signature.
    Inspect {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
    },
    /// Boot a cartridge as a normal session and run it field by field.
    ///
    /// Guest exceptions and, with `--renderer`, RDP submissions are serviced
    /// as in the desktop and libretro adapters. Exit 0 when every requested
    /// field ran without a halt or, with `--until-output`, only when the
    /// text appears. A halt or a missing text exits 1.
    Run(RunArgs),
    /// Authenticate and execute a bounded cold IPL3 diagnostic.
    ///
    /// With a stop PC, exit 0 only when that PC is reached. Without a stop
    /// PC, exit 0 after running the requested budget. With `--until-output`,
    /// exit 0 only when the text appears. Other stops exit 1.
    Boot {
        /// A raw z64, v64 or n64 image.
        image: PathBuf,
        /// Maximum retired instructions, starting at the IPL2 handoff.
        #[arg(long, value_name = "N")]
        instruction_budget: u64,
        /// Stop before executing this 0x-prefixed virtual address.
        #[arg(long, value_name = "PC", value_parser = parse_boot_pc)]
        stop_at: Option<VirtualAddress>,
        /// Output encoding.
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Select reference execution or integer IR with reference fallback.
        #[arg(long, value_enum, default_value_t = BootEngine::Reference)]
        engine: BootEngine,
        /// Attach an IS-Viewer 64 board and report the text the guest sends.
        #[arg(long)]
        is_viewer: bool,
        /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
        #[arg(long)]
        expansion_pak: bool,
        /// Stop successfully once the IS-Viewer text contains this string.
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
    },
}

#[derive(clap::Args)]
struct RunArgs {
    /// A raw z64, v64 or n64 image.
    image: PathBuf,
    /// Maximum field requests. A request ends at a VI field start or after
    /// the session's per-request retirement limit while the VI is blank.
    #[arg(long, value_name = "N")]
    fields: u64,
    /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
    #[arg(long)]
    expansion_pak: bool,
    /// Attach an IS-Viewer 64 board and report the text the guest sends.
    #[arg(long)]
    is_viewer: bool,
    /// Stop successfully once the IS-Viewer text contains this string.
    #[arg(long, value_name = "TEXT", requires = "is_viewer")]
    until_output: Option<String>,
    /// Render RDP submissions on a Vulkan device (needs the `rdp` feature).
    #[arg(long)]
    renderer: bool,
    /// Output encoding.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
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
        /// Record up to N executed PCs per case; zero disables tracing.
        #[arg(long, value_name = "N", default_value_t = 0)]
        trace_budget: usize,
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

#[derive(Clone, Copy, ValueEnum)]
enum BootEngine {
    Reference,
    IntegerIr,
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
                    skip,
                },
        }) => run_cases(manifests, format, instruction_budget, trace_budget, skip),
        Some(Command::Cartridge { action }) => {
            let result = match action {
                CartridgeAction::Run(args) => run_cartridge(args),
                CartridgeAction::Inspect { image } => {
                    inspect_cartridge(&image).map(|()| ExitCode::SUCCESS)
                }
                CartridgeAction::Boot {
                    image,
                    instruction_budget,
                    stop_at,
                    format,
                    engine,
                    is_viewer,
                    expansion_pak,
                    until_output,
                } => boot_cartridge(
                    &image,
                    BootLimits {
                        instruction_budget,
                        stop_at,
                        until_output,
                    },
                    format,
                    engine,
                    BootBoard {
                        is_viewer,
                        expansion_pak,
                    },
                ),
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

fn read_cartridge(path: &Path) -> Result<CartridgeImage, String> {
    let bytes = case::read_bounded(path, CARTRIDGE_ROM_MAX_BYTES as u64, "cartridge image")
        .map_err(|error| error.to_string())?;
    CartridgeImage::from_bytes(bytes)
        .map_err(|error| format!("cartridge image {}: {error}", path.display()))
}

fn inspect_cartridge(path: &Path) -> Result<(), String> {
    let image = read_cartridge(path)?;
    let header = image.header();
    println!("Bytes {}", image.bytes().len());
    println!("SHA-256 {}", result::lower_hex(&image.sha256()));
    println!("Header entry {}", result::hex32(header.entry_word));
    println!("Game code {}", result::lower_hex(&header.game_code));
    println!("Version {}", header.version);
    let checksum = image.ipl2_checksum(0x3f);
    let check = if checksum == [0xa5, 0x36, 0xc0, 0xf1, 0xd8, 0x59] {
        "match"
    } else {
        "mismatch"
    };
    println!(
        "IPL2 checksum (CIC 6102/7101) {} ({check})",
        result::lower_hex(&checksum)
    );
    Ok(())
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
}

struct BootBoard {
    is_viewer: bool,
    expansion_pak: bool,
}

const OUTPUT_CHECK_SLICE: u64 = 1_000_000;

fn boot_cartridge(
    path: &Path,
    limits: BootLimits,
    format: Format,
    engine: BootEngine,
    board: BootBoard,
) -> Result<ExitCode, String> {
    let BootBoard {
        is_viewer,
        expansion_pak,
    } = board;
    let image = read_cartridge(path)?;
    let cartridge_sha256 = result::lower_hex(&image.sha256());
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
    let mut output = IsViewerOutput::default();
    let mut found_output = false;
    // Always issue one request so that a zero budget still checks the stop PC.
    loop {
        let request = RunRequest {
            stop_at: limits.stop_at,
            instruction_budget: (limits.instruction_budget - report.retired).min(slice),
            event_at: None,
        };
        let step = match engine {
            BootEngine::Reference => machine.run(request),
            BootEngine::IntegerIr => {
                let execution = machine.run_integer_ir(request);
                *ir_retired.as_mut().expect("integer IR count") += execution.ir_retired;
                execution.run
            }
        };
        report.retired += step.retired;
        report.exit = step.exit;
        let drained = machine.take_is_viewer_output();
        if let Some(text) = &limits.until_output {
            // Only the new bytes and an overlap can complete a first match.
            let overlap = output
                .bytes
                .len()
                .saturating_sub(text.len().saturating_sub(1));
            output.bytes.extend_from_slice(&drained.bytes);
            found_output = contains_bytes(&output.bytes[overlap..], text.as_bytes());
        } else {
            output.bytes.extend_from_slice(&drained.bytes);
        }
        output.dropped += drained.dropped;
        if found_output
            || step.exit != ExecutionExit::BudgetExhausted
            || report.retired >= limits.instruction_budget
        {
            break;
        }
    }
    let stop_at = limits.stop_at;
    let pc = result::hex64(machine.observe_cpu().pc.0);
    let state_digest = result::lower_hex(&machine.state_digest());
    let (stop_reason, stop_detail) = result::stop_reason(report.exit);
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
            if let Some(ir_retired) = ir_retired {
                println!("Engine integer-ir");
                println!("IR retired {ir_retired}");
                println!("Reference fallback retired {}", report.retired - ir_retired);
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
            if let Some(ir_retired) = ir_retired {
                json["execution"] = serde_json::json!({
                    "engine": "integer-ir",
                    "ir_retired": ir_retired,
                    "reference_retired": report.retired - ir_retired,
                });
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

fn run_cartridge(args: RunArgs) -> Result<ExitCode, String> {
    use pinch64_host::{CartridgeField, CartridgeSession, LaunchHardware};
    let bytes = case::read_bounded(
        &args.image,
        CARTRIDGE_ROM_MAX_BYTES as u64,
        "cartridge image",
    )
    .map_err(|error| error.to_string())?;
    let hardware = LaunchHardware {
        expansion_pak: args.expansion_pak,
        is_viewer: args.is_viewer,
    };
    let mut session = CartridgeSession::boot_with_hardware(bytes, None, hardware)
        .map_err(|error| format!("{}: {error}", args.image.display()))?;
    if args.renderer {
        attach_renderer(&mut session, args.expansion_pak)?;
    }
    let mut output = IsViewerOutput::default();
    let mut found_output = false;
    let (mut requests, mut fields) = (0u64, 0u64);
    let mut halt = None;
    while requests < args.fields {
        let field = session.run_field(pinch64_core::ControllerState::default());
        requests += 1;
        let drained = session.take_is_viewer_output();
        let overlap = match &args.until_output {
            Some(text) => output
                .bytes
                .len()
                .saturating_sub(text.len().saturating_sub(1)),
            None => output.bytes.len(),
        };
        output.bytes.extend_from_slice(&drained.bytes);
        output.dropped += drained.dropped;
        if let Some(text) = &args.until_output {
            found_output = contains_bytes(&output.bytes[overlap..], text.as_bytes());
        }
        match field {
            CartridgeField::Field => fields += 1,
            CartridgeField::NoField => {}
            CartridgeField::Halted(reason) => {
                halt = Some(describe_halt(&reason));
                break;
            }
        }
        if found_output {
            break;
        }
    }
    let machine = session.machine();
    let cpu = machine.observe_cpu();
    let pc = result::hex64(cpu.pc.0);
    let retired = cpu.time.retired();
    let state_digest = result::lower_hex(&machine.state_digest());
    let cartridge_sha256 = result::lower_hex(&session.cartridge_sha256());
    match args.format {
        Format::Text => {
            println!("Cartridge SHA-256 {cartridge_sha256}");
            println!("Requests {requests}");
            println!("Fields {fields}");
            println!("PC {pc}");
            println!("Retired {retired}");
            println!("Halt {}", halt.as_deref().unwrap_or("none"));
            println!("State digest {state_digest}");
            if args.is_viewer {
                println!("IS-Viewer bytes {}", output.bytes.len());
                println!("IS-Viewer dropped {}", output.dropped);
                if args.until_output.is_some() {
                    println!("Output found {found_output}");
                }
                println!("--- IS-Viewer output ---");
                print!("{}", String::from_utf8_lossy(&output.bytes));
            }
        }
        Format::Json => {
            let mut json = serde_json::json!({
                "cartridge_sha256": cartridge_sha256,
                "requests": requests,
                "fields": fields,
                "pc": pc,
                "retired": retired,
                "halt": halt,
                "state_digest": state_digest,
            });
            if args.is_viewer {
                json["is_viewer"] = serde_json::json!({
                    "output": String::from_utf8_lossy(&output.bytes),
                    "bytes": output.bytes.len(),
                    "dropped": output.dropped,
                });
                if args.until_output.is_some() {
                    json["is_viewer"]["output_found"] = found_output.into();
                }
            }
            println!("{json}");
        }
    }
    let completed = if args.until_output.is_some() {
        found_output
    } else {
        halt.is_none()
    };
    Ok(if completed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The halt as `kind stop_reason` plus the stop detail, in the
/// `cartridge boot` vocabulary.
fn describe_halt(halt: &pinch64_host::Halt) -> String {
    let (kind, exit) = match halt {
        pinch64_host::Halt::Machine(exit) => ("machine", *exit),
        pinch64_host::Halt::Stalled(exit) => ("stalled", *exit),
        #[cfg(feature = "rdp")]
        pinch64_host::Halt::Render(error) => return format!("render {error}"),
    };
    let (reason, detail) = result::stop_reason(exit);
    match detail {
        Some(detail) => format!("{kind} {reason}: {detail}"),
        None => format!("{kind} {reason}"),
    }
}

#[cfg(feature = "rdp")]
fn attach_renderer(
    session: &mut pinch64_host::CartridgeSession,
    expansion_pak: bool,
) -> Result<(), String> {
    let renderer = if expansion_pak {
        pinch64_host::Renderer::with_expansion_pak()
    } else {
        pinch64_host::Renderer::new()
    }
    .map_err(|error| format!("renderer: {error}"))?;
    if session.attach_renderer(renderer) {
        Ok(())
    } else {
        Err(String::from("renderer: the session did not accept it"))
    }
}

#[cfg(not(feature = "rdp"))]
fn attach_renderer(_: &mut pinch64_host::CartridgeSession, _: bool) -> Result<(), String> {
    Err(String::from(
        "--renderer needs a build with the `rdp` feature",
    ))
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn run_cases(
    manifests: Vec<PathBuf>,
    format: Format,
    instruction_budget: Option<u64>,
    trace_budget: usize,
    skip: Vec<String>,
) -> ExitCode {
    let budgets = Budgets {
        instructions: instruction_budget,
        trace_entries: trace_budget,
    };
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
