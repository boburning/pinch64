// SPDX-License-Identifier: GPL-3.0-or-later

//! `pinch64 cartridge room`: play a controller script with another process
//! through [`pinch64_room`], and report the same replay trace lines as
//! `cartridge run`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use pinch64_core::{ControllerState, Engine};
use pinch64_host::movie::{Cartridge, Render};
use pinch64_host::script::Script;
use pinch64_host::session::{Contract, ContractParts, Timeline};
use pinch64_host::{CartridgeField, CartridgeSession, LaunchHardware};
use pinch64_room::{Arrival, Door, Guest, Host, Invite, MAX_DELAY, Offer, Reason, Room};

use super::rollback::{booted, contract_renderer};
use crate::result::lower_hex;
use crate::{Format, StartupStage};

/// An invitation is one short line.
const INVITE_READ_LIMIT: u64 = 1024;

#[derive(clap::Args)]
pub struct RoomArgs {
    /// A raw z64, v64 or n64 image.
    image: PathBuf,
    /// Host a room at this address of this computer, such as
    /// 192.0.2.7:0. Port 0 picks a free port.
    #[arg(
        long,
        value_name = "ADDRESS",
        required_unless_present = "join",
        requires_all = ["invite_out", "guest_port", "delay"],
        value_parser = host_address,
    )]
    host: Option<SocketAddr>,
    /// Join the room of the invitation in FILE.
    #[arg(long, value_name = "FILE", conflicts_with = "host")]
    join: Option<PathBuf>,
    /// Write the invitation to this new file, readable only by its owner on
    /// Unix. Whoever reads it can join.
    #[arg(long, value_name = "FILE", requires = "host")]
    invite_out: Option<PathBuf>,
    /// Port PORT (1–4), connected by the host's script, is the guest's.
    /// Repeatable. The host plays the other connected ports.
    #[arg(long, value_name = "PORT", requires = "host", value_parser = clap::value_parser!(u8).range(1..=4))]
    guest_port: Vec<u8>,
    /// Apply both players' controllers this many requests late (0–15).
    #[arg(long, value_name = "REQUESTS", requires = "host", value_parser = clap::value_parser!(u32).range(..=i64::from(MAX_DELAY)))]
    delay: Option<u32>,
    /// Number of VI field requests. The other player may run another number.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    fields: u32,
    /// A per-field controller script. Only this player's ports are read,
    /// and they must stay connected.
    #[arg(long, value_name = "FILE")]
    input: PathBuf,
    /// Boot with this file as the cartridge save board's committed bytes.
    /// It is only read.
    #[arg(long, value_name = "FILE")]
    save: Option<PathBuf>,
    /// Install the Expansion Pak (four 2 MiB RDRAM devices, 8 MiB).
    #[arg(long)]
    expansion_pak: bool,
    /// Render RDP work and scan out each field with paraLLEl-RDP on the
    /// first usable Vulkan device (requires the `rdp` build feature).
    #[arg(long)]
    render: bool,
    /// Run the guest on the fast engine, as for `cartridge run`. The session
    /// contract names the timing, so both players must choose the same.
    #[arg(long)]
    fast: bool,
    /// Give up when the other player does not come, or nothing that a
    /// request needs arrives, for this many seconds. A cut link can come
    /// back until then.
    #[arg(long, value_name = "SECONDS", default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=3600))]
    wait: u64,
    /// Output encoding.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

fn host_address(text: &str) -> Result<SocketAddr, String> {
    let address: SocketAddr = text
        .parse()
        .map_err(|_| String::from("expected IP:PORT, or [IPv6]:PORT"))?;
    if address.ip().is_unspecified() {
        return Err(String::from(
            "the invitation names this address, so it must be one of this computer's",
        ));
    }
    Ok(address)
}

/// The machine this player booted, for the contract of a session with these
/// ports and this delay.
struct Booted {
    session: CartridgeSession,
    script: Script,
    parts: Box<dyn Fn([bool; 4], u32) -> Contract>,
}

fn boot(args: &RoomArgs) -> Result<Booted, String> {
    let fail = |stage| args.format.startup_failure(stage);
    let bytes = crate::case::read_bounded(
        &args.image,
        pinch64_core::CARTRIDGE_ROM_MAX_BYTES as u64,
        "cartridge image",
    )
    .inspect_err(|_| fail(StartupStage::ReadImage))
    .map_err(|error| error.to_string())?;
    let save = args
        .save
        .as_deref()
        .map(|path| {
            crate::case::read_bounded(path, super::SAVE_READ_LIMIT, "save file")
                .map(Vec::into_boxed_slice)
        })
        .transpose()
        .inspect_err(|_| fail(StartupStage::ReadSave))
        .map_err(|error| error.to_string())?;
    let save_id = save.as_deref().map(pinch64_host::sha256_hex);
    let hardware = LaunchHardware {
        expansion_pak: args.expansion_pak,
        ..LaunchHardware::default()
    };
    let image = pinch64_core::CartridgeImage::from_bytes(bytes)
        .map_err(pinch64_host::CartridgeLoadError::Image)
        .inspect_err(|_| fail(StartupStage::Boot))
        .map_err(|error| format!("{}: {error}", args.image.display()))?;
    let cartridge = Cartridge::of(&image);
    let (script, _) =
        super::load_script(&args.input, false).inspect_err(|_| fail(StartupStage::Input))?;
    if let Some((port, device)) = pinch64_host::AutoPak::special_device((&image).into(), [true; 4])
    {
        fail(StartupStage::Input);
        let name = match device {
            pinch64_host::SpecialDevice::RequiredVoice => "the Voice Recognition Unit",
            pinch64_host::SpecialDevice::OptionalMouse => "the N64 Mouse",
            pinch64_host::SpecialDevice::EmptyTransfer => "a Transfer Pak",
        };
        return Err(format!(
            "rooms cannot synchronize {name} on port {}. Use cartridge run for solo play",
            port + 1
        ));
    }
    let accessory = super::paks::verified_rumble(image.sha256(), script.start());
    let mut session = CartridgeSession::boot_image(image, save, hardware, accessory)
        .inspect_err(|_| fail(StartupStage::Boot))
        .map_err(|error| format!("{}: {error}", args.image.display()))?;
    if !cfg!(feature = "native-rsp") {
        session.set_native_rsp(false);
    }
    if args.fast {
        session.set_engine(Engine::Fast);
    }
    let program = lower_hex(&session.cartridge_sha256());
    let mut start = booted(&session, hardware, save_id);
    let (script, clock) = super::check_script(
        &args.input.display().to_string(),
        script,
        &program,
        &mut start,
        Some(args.fields),
        hardware,
        &[],
    )
    .inspect_err(|_| fail(StartupStage::Input))?;
    if let Some(clock) = clock {
        assert!(
            session.set_cartridge_clock(clock),
            "a booted session with a clock accepts a whole-second state"
        );
    }
    let renderer = contract_renderer(args.render).inspect_err(|_| fail(StartupStage::Renderer))?;
    if args.render {
        super::attach_renderer(
            &mut session,
            hardware.expansion_pak,
            1,
            true,
            false,
            args.format,
        )?;
    }
    let native_rsp = session.native_rsp();
    let timing = session.requested_engine().timing_profile();
    let parts = move |connected, delay| {
        Contract::new(&ContractParts {
            core: &pinch64_core::snapshot_schema(),
            host: &pinch64_host::session::host_build(),
            render: match renderer {
                Some(_) => Render::Scale(1),
                None => Render::Off,
            },
            renderer: renderer.as_ref(),
            timing: &timing,
            native_rsp,
            cartridge,
            program: &program,
            patches: &[],
            cheats: &[],
            start: &start,
            connected,
            timeline: Timeline::Delay(delay),
        })
    };
    Ok(Booted {
        session,
        script,
        parts: Box::new(parts),
    })
}

/// Refuse a script that leaves one of this player's ports empty.
fn check_ports(args: &RoomArgs, script: &Script, ours: [bool; 4]) -> Result<(), String> {
    for request in 0..args.fields {
        let ports = script.ports_at(u64::from(request));
        if let Some(port) = (0..4).find(|&port| ours[port] && ports[port].is_none()) {
            return Err(format!(
                "{}: port {} is this player's, but request {request} has no controller there",
                args.input.display(),
                port + 1
            ));
        }
    }
    Ok(())
}

/// Meet the other player. Gives the room, its terms and this player's ports.
fn meet(args: &RoomArgs, booted: &Booted) -> Result<(Room, Offer, [bool; 4]), String> {
    let wait = Duration::from_secs(args.wait);
    if let Some(path) = &args.join {
        let label = format!("--join {}", path.display());
        let bytes = crate::case::read_bounded(path, INVITE_READ_LIMIT, "--join")
            .map_err(|error| error.to_string())?;
        let invite: Invite = String::from_utf8_lossy(&bytes)
            .parse()
            .map_err(|error| format!("{label}: {error}"))?;
        let guest = Guest::join(&invite, wait).map_err(|error| format!("{label}: {error}"))?;
        let offer = guest.offer().clone();
        let ours = offer.ports();
        check_ports(args, &booted.script, ours)?;
        let room = guest
            .accept(&(booted.parts)(offer.connected(), offer.delay()))
            .map_err(|error| format!("{label}: {error}"))?;
        return Ok((room, offer, ours));
    }
    let address = args.host.expect("--host or --join");
    let connected = booted.script.ports_at(0).map(|port| port.is_some());
    let mut theirs = [false; 4];
    for port in &args.guest_port {
        theirs[usize::from(port - 1)] = true;
    }
    let ours = std::array::from_fn(|port| connected[port] && !theirs[port]);
    check_ports(args, &booted.script, ours)?;
    let contract = (booted.parts)(connected, args.delay.expect("--host requires --delay"));
    let offer = Offer::new(contract, &[theirs]).map_err(|error| error.to_string())?;
    let mut host = Host::open(
        &[address.ip()],
        address.port(),
        offer.clone(),
        Door::Invited,
    )
    .map_err(|error| format!("--host: {error}"))?;
    let path = args
        .invite_out
        .as_deref()
        .expect("--host requires --invite-out");
    super::write_new_private(path, format!("{}\n", host.invite()).as_bytes())
        .map_err(|error| format!("--invite-out {}: {error}", path.display()))?;
    match host.wait(wait).map_err(|error| error.to_string())? {
        Arrival::Joined(room) => Ok((room, offer, ours)),
        Arrival::Refused(error) => Err(error.to_string()),
        Arrival::Nobody | Arrival::Knock(_) | Arrival::Withdrawn | Arrival::Seated(_) => {
            Err(format!("nobody joined within {} seconds", args.wait))
        }
    }
}

fn reason(reason: Reason) -> &'static str {
    match reason {
        Reason::Left => "left",
        Reason::Lost => "lost",
        Reason::Broken => "broken",
    }
}

pub fn run(args: &RoomArgs) -> Result<ExitCode, String> {
    let mut booted = boot(args)?;
    let (mut room, offer, ours) =
        meet(args, &booted).inspect_err(|_| args.format.startup_failure(StartupStage::Room))?;
    let session = &mut booted.session;
    let mut fields = Vec::new();
    let mut halt = None;
    let mut problem = None;
    let mut longest_wait = Duration::ZERO;
    let begun = Instant::now();
    for request in 0..args.fields {
        let entry = booted.script.ports_at(u64::from(request));
        room.submit(entry.map(Option::<ControllerState>::unwrap_or_default));
        let asked = Instant::now();
        let ports = room.take(Duration::from_secs(args.wait));
        longest_wait = longest_wait.max(asked.elapsed());
        let Some(ports) = ports else {
            problem = Some(format!(
                "{} for {} seconds",
                if room.away() {
                    "the link to the other player was cut"
                } else {
                    "the other player is there but sent nothing"
                },
                args.wait
            ));
            break;
        };
        if let Some(request) = room.parted() {
            problem = Some(format!(
                "the two machines differ since before request {}",
                request + 1
            ));
            break;
        }
        let (outcome, image) = match session.run_field_with_ports(ports) {
            CartridgeField::Field => ("field", super::scanout(session)),
            CartridgeField::NoField => ("no_field", None),
            CartridgeField::Halted(stop) => {
                halt = Some(super::describe_halt(&stop));
                ("halted", None)
            }
        };
        let batches = session.take_audio();
        room.ran(&session.machine().observe_cpu(), &batches);
        fields.push(serde_json::json!({
            "index": request + 1,
            "outcome": outcome,
            "ticks": session.machine().observe_cpu().time.ticks(),
            "replay_trace": super::replay_trace(request, session, image.as_ref(), &batches),
        }));
        if halt.is_some() {
            break;
        }
        if room.restarting().is_some() {
            session.reset();
        }
    }
    let elapsed = begun.elapsed();
    let departed = room.departed();
    let rests_from = room.rests_from();
    room.leave();
    let complete = halt.is_none() && problem.is_none();
    if let Some(problem) = &problem {
        eprintln!("incomplete: {problem}");
    }
    match args.format {
        Format::Json => println!(
            "{}",
            serde_json::json!({
                "format": "pinch64-cartridge-room",
                "version": 1,
                "cartridge_sha256": lower_hex(&session.cartridge_sha256()),
                "engine": match session.engine() {
                    Engine::Exact => "reference",
                    Engine::Fast => "fast",
                },
                "timing": {"requested": session.requested_engine().timing_profile()},
                "role": if args.join.is_some() { "guest" } else { "host" },
                "ports": (1..=4).filter(|port| ours[port - 1]).collect::<Vec<_>>(),
                "input_delay": offer.delay(),
                "requested_fields": args.fields,
                "complete": complete,
                "halt": halt.as_ref().map(|(kind, detail)| serde_json::json!({
                    "kind": kind,
                    "detail": detail,
                })),
                "problem": problem,
                "other_player": {
                    "departed": departed.map(reason),
                    "rests_from": rests_from.map(|request| request + 1),
                },
                "elapsed_ns": elapsed.as_nanos() as u64,
                "longest_wait_ns": longest_wait.as_nanos() as u64,
                "fields": fields,
            })
        ),
        Format::Text => {
            for field in &fields {
                println!("{}", field["replay_trace"].as_str().expect("a trace line"));
            }
            println!("Input delay {} requests", offer.delay());
            if let Some(departed) = departed {
                println!("The other player is gone ({})", reason(departed));
            }
            if let Some(request) = rests_from {
                println!("Its controllers rest from request {}", request + 1);
            }
            if let Some((kind, _)) = &halt {
                println!("Halted: {kind}");
            }
        }
    }
    Ok(if complete {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
