// SPDX-License-Identifier: GPL-3.0-or-later

//! A bounded live run and its device-free check. Build from plan text
//! for each process. No input path selects an existing shared library.

mod fallback;
mod launch;
mod learn;
mod memory;

use super::{Cartridge, Fallback, Launch, Native, Requests, compile};
use pinch64_host::CARTRIDGE_FIELD_BUDGET;
use pinch64_hybrid::{rsp, thread_cpu_time};
use pinch64_hybrid_machine::{
    BusIdentity, BusTiming, CARTRIDGE_ROM_MAX_BYTES, CartridgeCpu, CartridgeImage, CpuShare,
    ExecutionExit, RdpCompletion, RdpOutput,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;

type Error = Box<dyn std::error::Error>;

pub(super) fn execute(action: Cartridge) -> Result<Value, Error> {
    match action {
        Cartridge::NativeBuild { plan, directory } => {
            let plan = fs::read_to_string(&plan).map_err(|e| format!("{}: {e}", plan.display()))?;
            let built =
                compile::build(&plan, &directory).map_err(|e| format!("native-build: {e}"))?;
            Ok(json!(built))
        }
        Cartridge::Run {
            requests,
            native,
            record,
            discard_draws,
            launch,
            fallback,
            rom,
        } => run(
            &rom,
            requests,
            &native,
            record.as_deref(),
            discard_draws,
            &launch,
            &fallback,
        ),
        Cartridge::BusReplay {
            log,
            identity,
            plan,
        } => {
            let receipt = read_identity(&identity)?;
            let input = BufReader::new(File::open(log)?);
            let result = match plan {
                Some(path) => receipt.replay_with_functions(input, prepare(&path)?),
                None => receipt.replay(input),
            };
            let counts = result.map_err(|e| {
                format!(
                    "bus-replay: segment {}, {:?} at {:?} after {} checkpoints: {:?}",
                    e.segment, e.at, e.pc, e.matched_checkpoints, e.failure
                )
            })?;
            let mut result = json!(counts);
            result["execution"] = json!("untimed");
            result["recording"] = json!(receipt);
            Ok(result)
        }
    }
}

fn read_identity(path: &Path) -> Result<BusIdentity, Error> {
    // A v2 receipt has fixed fields and fits in 1 KiB. Allow indentation.
    const LIMIT: u64 = 4096;
    const INVALID: &str = "invalid bus identity or recording timing";
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(INVALID.into());
    }
    // The typed reader catches duplicate fields and checks each cost.
    // Serde also accepts positional arrays for structs. Require the same
    // named JSON receipt the recorder writes and the trial checks.
    let id: BusIdentity = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if serde_json::from_slice::<Value>(&bytes).map_err(|_| INVALID)? != json!(id) {
        return Err(INVALID.into());
    }
    Ok(id)
}

fn prepare(path: &Path) -> Result<Arc<compile::Prepared>, Error> {
    let plan = fs::read_to_string(path)?;
    Ok(Arc::new(compile::Prepared::compile(&plan)?))
}

/// Stop when this many requests ended before the CPU took over.
const MAX_BOOT_REQUESTS: u64 = 600;

fn private_file(path: &Path) -> std::io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn hex(bytes: [u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        write!(out, "{b:02x}").unwrap();
    }
    out
}

fn run(
    rom: &Path,
    requests: Requests,
    native: &Native,
    record: Option<&Path>,
    discard_draws: bool,
    launch: &Launch,
    fallback: &Fallback,
) -> Result<Value, Error> {
    let fields = requests.fields.get();
    if fallback.fallback_record.is_some() && !rom.is_file() {
        return Err("expected a regular cartridge file".into());
    }
    let mut bytes = Vec::new();
    File::open(rom)?
        .take(CARTRIDGE_ROM_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let image = CartridgeImage::from_bytes(bytes)?;
    let digest = image.sha256();
    let (mut boot, input) = launch::start(image, launch, fields).map_err(|error| -> Error {
        if fallback.fallback_record.is_some() {
            // The reason can quote the script or name the private inputs.
            "cannot launch the fallback run".into()
        } else {
            error
        }
    })?;
    if discard_draws && !boot.set_rdp_output(RdpOutput::Host) {
        return Err("cannot take the cartridge's drawing commands".into());
    }
    let mut cpu = CartridgeCpu::request_with_rsp(boot)
        .map_err(|_| "cartridge or host cannot use the research engine")?;
    let mut capture = if let Some(output) = fallback.fallback_record.as_deref() {
        Some(fallback::Capture::start(
            &mut cpu,
            output,
            fallback,
            native.plan.as_deref().ok_or("missing fallback plan")?,
            record,
            digest,
        )?)
    } else {
        if let Some(plan) = &native.plan {
            cpu.set_cpu_functions(Some(prepare(plan)?));
        }
        None
    };
    let mut lessons = native
        .learn
        .as_deref()
        .map(learn::Lessons::start)
        .transpose()?;
    if let Some(dir) = record {
        fs::DirBuilder::new().mode(0o700).create(dir)?;
        cpu.start_bus_log(BufWriter::new(private_file(&dir.join("bus.log"))?))?;
    }

    let mut stops = Vec::new();
    let mut samples = Vec::new();
    let mut next_request = 0;
    let mut tasks = RspTasks::default();
    // Exclude plan compilation, the final digest and file close. This
    // measurement never enters a guest result or a timing decision.
    let mut start = thread_cpu_time();
    while stops.len() < fields as usize {
        let request = next_request;
        input.hold(&mut cpu, request)?;
        next_request += 1;
        let event = next_field(&mut cpu, &mut tasks, capture.as_mut(), lessons.as_mut()).map_err(
            |error| -> Error {
                if capture.is_some() {
                    // A stop can include the private instruction or address.
                    "cartridge stopped before completing the fallback run".into()
                } else {
                    error
                }
            },
        )?;
        if cpu.takeover().is_none() {
            // A commercial boot can cross fields before its program starts.
            // The run counts fields from takeover, so go on without one.
            if next_request == MAX_BOOT_REQUESTS {
                return Err("no takeover within the boot's requests".into());
            }
            start = thread_cpu_time();
            continue;
        }
        if let Some(lessons) = &mut lessons {
            lessons.after_field(&mut cpu, request);
        }
        if requests.share_by_request {
            samples.push((request, cpu.cpu_share().ok_or("incomplete CPU counts")?));
        }
        stops.push(json!({
            "event_tick": event,
            "ticks": cpu.observe_cpu().time.ticks(),
            "at": cpu.position(),
        }));
        // Finish adds the checkpoint for the last request.
        if record.is_some() && stops.len() < fields as usize && !cpu.checkpoint_bus_log() {
            return Err("cannot record field checkpoint".into());
        }
    }

    let elapsed = start.and_then(|t| thread_cpu_time()?.checked_sub(t));
    let takeover = cpu.takeover().ok_or("run ended before takeover")?;
    let share = cpu.cpu_share().ok_or("incomplete CPU counts")?;
    if let Some(dir) = record {
        let receipt = cpu.finish_bus_log()?;
        serde_json::to_writer(private_file(&dir.join("identity.json"))?, &receipt)?;
    }
    // Keep the host CPU partition out of the comparable guest report.
    let mut result = json!({
        "report": {
            "rom_sha256": hex(digest),
            "timing": BusTiming.profile(),
            "drawing_percent": BusTiming::DRAWING_PERCENT,
            "takeover_ticks": takeover.ticks(),
            "fields": stops,
            "cpu": cpu.observe_cpu(),
            "state_digest": hex(cpu.state_digest()),
            "rsp": {
                "compiled": cpu.rsp_region_words(),
                "interpreted": cpu.rsp_retired(),
            },
        },
        "share": share,
        "thread_cpu_ns": elapsed.map(|time| time.as_nanos()),
    });
    if requests.share_by_request {
        result["share_by_request"] = request_shares(samples)?;
    }
    if let Some(launch) = input.report() {
        result["report"]["launch"] = launch;
    }
    if discard_draws {
        result["report"]["draws_discarded"] = json!(true);
    }
    if let Some(lessons) = lessons {
        result["learned"] = lessons.finish()?;
    }
    if let Some(capture) = capture {
        let words = cpu
            .finish_fallback_record()
            .ok_or("incomplete fallback counts")?;
        result["fallback"] = capture.write(words, cpu.observe_rdram(), &result["report"], share)?;
    }
    Ok(result)
}

// The first sample starts at takeover, even partway through a request.
// Convert the cumulative counts outside the timed loop.
fn request_shares(samples: Vec<(u64, CpuShare)>) -> Result<Value, Error> {
    let mut previous = CpuShare::default();
    let mut rows = Vec::with_capacity(samples.len());
    for (request, current) in samples {
        let delta = |end: u64, start| end.checked_sub(start).ok_or("CPU count went backwards");
        let share = CpuShare {
            compiled: delta(current.compiled, previous.compiled)?,
            interpreted: delta(current.interpreted, previous.interpreted)?,
            stepped_inside: delta(current.stepped_inside, previous.stepped_inside)?,
            stepped_outside: delta(current.stepped_outside, previous.stepped_outside)?,
            by_word: delta(current.by_word, previous.by_word)?,
        };
        if share.by_word > share.compiled {
            return Err("inconsistent compiled CPU counts".into());
        }
        rows.push(json!({"request": request, "share": share}));
        previous = current;
    }
    Ok(Value::Array(rows))
}

/// Finish a pending submission as if it had drawn nothing. Its guest time is
/// the same as with a renderer.
fn discard_draw(cpu: &mut CartridgeCpu) -> Result<(), Error> {
    if let Some(draw) = cpu
        .pending_draw()
        .map_err(|_| "incomplete drawing commands")?
    {
        draw.finish(RdpCompletion::default())
            .map_err(|_| "cannot finish a discarded draw")?;
    }
    Ok(())
}

type RspKey = ([u8; 4096], u16);

/// Compiled RSP code by the image and entry it was made for. A game switches
/// between a few programs many times a second.
#[derive(Default)]
struct RspTasks {
    current: Option<RspKey>,
    /// All but the current one.
    made: HashMap<RspKey, rsp::Prepared>,
}

impl RspTasks {
    fn prepare(&mut self, cpu: &mut CartridgeCpu) -> Result<(), Error> {
        let Some((pc, image)) = cpu.running_rsp() else {
            return Ok(());
        };
        if self.current.as_ref().is_some_and(|(now, _)| now == image) {
            return Ok(());
        }
        let key = (*image, pc);
        let code = match self.made.remove(&key) {
            Some(code) => code,
            None => rsp::Prepared::compile(image, &[0, pc])?,
        };
        let last = cpu.take_rsp_region();
        if let Some((key, code)) = self.current.replace(key).zip(last) {
            self.made.insert(key, code);
        }
        if !cpu.set_rsp_region(Some(code)) {
            return Err("cartridge refused the RSP region".into());
        }
        Ok(())
    }
}

fn next_field(
    cpu: &mut CartridgeCpu,
    tasks: &mut RspTasks,
    mut capture: Option<&mut fallback::Capture>,
    mut lessons: Option<&mut learn::Lessons>,
) -> Result<Option<u64>, Error> {
    let mut remaining = CARTRIDGE_FIELD_BUDGET;
    let mut retired_since_delivery = false;
    let mut unretired_at = None;
    let mut stalled_at = None;
    while remaining != 0 {
        // Sample between bounded requests, even on a long uninterrupted
        // field. A short task can finish entirely in the interpreter.
        tasks.prepare(cpu)?;
        if let Some(lessons) = &mut lessons {
            lessons.before_request(cpu);
        }
        let report = cpu.run_to_field(remaining.min(16_384));
        if let Some(capture) = &mut capture {
            capture.observe(cpu);
        }
        // A wait spends request budget without necessarily retiring.
        remaining = remaining.saturating_sub(report.retired);
        if report.retired != 0 {
            retired_since_delivery = true;
            unretired_at = None;
            stalled_at = None;
        }
        match report.exit {
            ExecutionExit::EventDue { at } => return Ok(Some(at.ticks())),
            ExecutionExit::BudgetExhausted => continue,
            // Only a machine that draws, see `run`, ends a request here.
            ExecutionExit::RdpOutputPending => discard_draw(cpu)?,
            ExecutionExit::InterruptDelivered
            | ExecutionExit::AddressErrorDelivered { .. }
            | ExecutionExit::WatchpointDelivered { .. }
            | ExecutionExit::ArithmeticOverflowDelivered
            | ExecutionExit::Cop0UnusableDelivered
            | ExecutionExit::Cop1UnusableDelivered
            | ExecutionExit::Cop2UnusableDelivered
            | ExecutionExit::FloatingPointExceptionDelivered
            | ExecutionExit::SoftwareExceptionDelivered { .. }
            | ExecutionExit::ReservedInstructionDelivered { .. }
            | ExecutionExit::TlbFaultDelivered { .. } => {
                // Match CartridgeSession's handling of repeated deliveries.
                // An interrupt followed by a fault in its handler is legal.
                if std::mem::take(&mut retired_since_delivery) {
                    continue;
                }
                remaining = remaining.saturating_sub(1);
                let now = cpu.observe_cpu().time;
                if unretired_at.replace(now) == Some(now) {
                    let digest = cpu.state_digest();
                    if stalled_at.replace(digest) == Some(digest) {
                        return Err(format!("cartridge stalled at {:?}", cpu.position()).into());
                    }
                } else {
                    stalled_at = None;
                }
            }
            exit => {
                return Err(format!("cartridge stopped at {:?}: {exit:?}", cpu.position()).into());
            }
        }
    }
    Ok(None)
}
