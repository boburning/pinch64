// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare a direct-load recording and M1 scanouts independently of the
//! SDL mapping and host script writer. Check rumble on a separate boot.

use super::{
    DesktopOptions, active,
    desktop::Desktop,
    device::*,
    feedback::{playback, summarize},
    finish, seconds, stick,
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_control::{Deadline, open_regular};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    process::{Command, ExitCode},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    desktop: DesktopOptions,
    /// M1 direct-load diagnostic.
    #[arg(long, default_value = "cases/m1-input-video-audio/program.bin")]
    program: PathBuf,
    /// Cartridge whose guest runs the Rumble Pak motor on controller 1.
    #[arg(long)]
    rumble_image: PathBuf,
    /// Seconds per complete pad state.
    #[arg(long, default_value = "0.5", value_parser = seconds)]
    hold: Duration,
    /// Number of fields in the rumble run.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..))]
    rumble_frames: u64,
}

type Controller = (u16, i8, i8);

// Desktop guide, Gamepads. Each line replaces the entire pad state.
// The left stick is the high byte of each SDL axis, after negating Y.
const STEPS: [(Changes, Controller); 23] = [
    (&[], (0, 0, 0)),
    (&[(Y, 1)], (0, 0, 0)),
    (&[(SELECT, 1)], (0, 0, 0)),
    (&[(ABS_RZ, 255)], (0, 0, 0)),
    (&[(A, 1)], (0x8000, 0, 0)),
    (&[(X, 1)], (0x4000, 0, 0)),
    (&[(ABS_Z, 255)], (0x2000, 0, 0)),
    (&[(ABS_Z, 100)], (0, 0, 0)),
    (&[(START, 1)], (0x1000, 0, 0)),
    (&[(HAT_Y, -1)], (0x0800, 0, 0)),
    (&[(HAT_Y, 1)], (0x0400, 0, 0)),
    (&[(HAT_X, -1)], (0x0200, 0, 0)),
    (&[(HAT_X, 1)], (0x0100, 0, 0)),
    (&[(TL, 1)], (0x0020, 0, 0)),
    (&[(TR, 1)], (0x0010, 0, 0)),
    (&[(ABS_RY, -32768)], (0x0008, 0, 0)),
    (&[(ABS_RY, 32767)], (0x0004, 0, 0)),
    (&[(ABS_RX, -32768)], (0x0002, 0, 0)),
    (&[(ABS_RX, 32767)], (0x0001, 0, 0)),
    (&[(ABS_X, stick(64)), (ABS_Y, -stick(32))], (0, 64, 32)),
    (
        &[(ABS_X, stick(-100)), (ABS_Y, -stick(-50))],
        (0, -100, -50),
    ),
    (&[(A, 1), (X, 1), (ABS_Z, 255), (START, 1)], (0xf000, 0, 0)),
    (&[], (0, 0, 0)),
];

// cases/m1-input-video-audio/README.md, Framebuffer. Expand the RGBA5551
// channels by replication. The trace hashes little-endian XRGB8888.
fn scanout_digest(buttons: u16) -> String {
    fn pixel(word: u16) -> [u8; 4] {
        let channel = |shift: u32| {
            let v = ((word >> shift) & 31) as u8;
            (v << 3) | (v >> 2)
        };
        [channel(1), channel(6), channel(11), 0]
    }
    let mut state = Sha256::new();
    for (left, right) in [(buttons | 1, 0xf801), (0x07c1, 0x003f)] {
        let mut row = pixel(left).repeat(160);
        row.extend_from_slice(&pixel(right).repeat(160));
        for _ in 0..120 {
            state.update(&row);
        }
    }
    format!("320x240:{}", hex::encode(state.finalize()))
}

fn recording(text: &str) -> Result<Vec<(u64, Controller)>> {
    let mut states = Vec::new();
    for line in text.lines() {
        let parts = line
            .split('#')
            .next()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>();
        match parts.as_slice() {
            [] | ["program", _] | ["start", "fresh"] | ["end", _] => continue,
            [n, buttons, x, y] => {
                let field = n.parse()?;
                ensure!(
                    states.last().is_none_or(|(prior, _)| *prior < field),
                    "recording fields out of order"
                );
                let bits = u16::from_str_radix(buttons.strip_prefix("0x").unwrap_or(buttons), 16)?;
                states.push((field, (bits, x.parse()?, y.parse()?)));
            }
            _ => anyhow::bail!("invalid controller 1 recording"),
        }
    }
    if states.first().is_none_or(|(field, _)| *field != 0) {
        states.insert(0, (0, (0, 0, 0)));
    }
    Ok(states)
}

fn inspect_input(phase: &mut Value, record: &str, trace: &str) -> Result<()> {
    let inputs = recording(record)?;
    let mut seen = inputs.iter().map(|(_, s)| *s).collect::<Vec<_>>();
    let mut wanted = STEPS.map(|(_, s)| s).to_vec();
    seen.dedup();
    wanted.dedup();
    phase["recorded states"] = json!(seen);
    phase["expected states"] = json!(wanted);
    phase["checks"]["recorded controller states match the pad"] = json!(seen == wanted);
    let mut remaining = wanted.iter();
    if seen != wanted && seen.iter().all(|state| remaining.any(|s| s == state)) {
        phase["hint"] = json!(
            "some pad states were never sampled: the build ran slower than --hold. Use a release build or a longer --hold"
        );
    }

    let mut scanouts = BTreeMap::new();
    for line in trace.lines() {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        let [n, _, digest, _] = parts.as_slice() else {
            anyhow::bail!("invalid trace row");
        };
        let field: u64 = n.parse()?;
        ensure!(
            scanouts.insert(field, *digest).is_none(),
            "duplicate trace field"
        );
    }

    let mut hits = json!({});
    for (i, &(field, (buttons, _, _))) in inputs.iter().enumerate() {
        let end = inputs
            .get(i + 1)
            .map_or(u64::MAX, |(n, _)| n.saturating_add(1));
        let expected = scanout_digest(buttons);
        let hit = scanouts
            .range(field..=end)
            .any(|(_, digest)| *digest == expected);
        hits[format!("0x{buttons:04X} from field {field}")] = json!(hit);
    }
    let all = hits.as_object().unwrap().values().all(|v| v == true);
    phase["guest scanouts"] = hits;
    phase["checks"]["guest draws every recorded button state"] = json!(all);
    Ok(())
}

fn hold(duration: Duration, stop: &AtomicBool) -> Result<()> {
    let start = Instant::now();
    while let Some(left) = duration.checked_sub(start.elapsed()) {
        active(stop)?;
        thread::sleep(left.min(Duration::from_millis(50)));
    }
    Ok(())
}

fn start(command: &mut Command, phase: &mut Value) -> Result<Desktop> {
    let args = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|s| s.to_string_lossy())
        .collect::<Vec<_>>();
    *phase = json!({"command":args,"checks":{}});
    Desktop::start(command)
}

// The desktop replaces both outputs even when the bytes are identical.
// A successful exit with an old recording or trace must never pass a rerun.
struct Capture {
    path: PathBuf,
    prior: Option<(u64, u64)>,
}

impl Capture {
    fn before(path: PathBuf) -> Result<Self> {
        let prior = match fs::metadata(&path) {
            Ok(meta) => {
                ensure!(meta.is_file(), "expected a regular capture file");
                Some((meta.dev(), meta.ino()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, prior })
    }

    fn read(self) -> Result<String> {
        let file = open_regular(&self.path)?;
        let meta = file.metadata()?;
        ensure!(
            self.prior != Some((meta.dev(), meta.ino())),
            "previous run's output"
        );
        let mut text = String::new();
        file.take(meta.len()).read_to_string(&mut text)?;
        Ok(text)
    }
}

fn inspect_rumble(phase: &mut Value, log: &[(f64, Value)], vibrating: bool, still: bool) {
    phase["force feedback"] = summarize(log);
    let evidence = playback(log);
    let no_warning = |text: &str| {
        !phase["stderr"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s.as_str().is_some_and(|s| s.contains(text)))
    };
    let accepted = no_warning("cannot vibrate");
    let attached = no_warning("has no gamepad to vibrate");
    let checks = &mut phase["checks"];
    checks["full-strength rumble uploaded"] = json!(evidence.full_upload);
    checks["rumble played"] = json!(evidence.full_play);
    checks["pad vibrated while the guest ran"] = json!(vibrating);
    checks["pad stopped through SDL before its node closed"] = json!(evidence.stopped_through_sdl);
    checks["pad still after exit"] = json!(still);
    checks["no vibration refusal"] = json!(accepted);
    checks["motor never ran without the pad"] = json!(attached);
}

impl Options {
    pub fn run(self, stop: &AtomicBool) -> Result<ExitCode> {
        fs::create_dir_all(&self.desktop.out)?;
        let mut report = json!({"pad":{"name":NAME,"vendor":format!("{VENDOR:04x}"),"product":format!("{PRODUCT:04x}")}});
        let mut pad = Pad::open(NAME.into())?;
        let run = (|| -> Result<()> {
            pad.event_node(stop)?;
            self.input(&mut pad, &mut report["input"], stop)?;
            pad.set(&[])?;
            self.rumble(&pad, &mut report["rumble"], stop)?;
            active(stop)
        })();
        if let Err(error) = pad.close() {
            report["cleanup errors"] = json!([format!("{error:#}")]);
            report["rumble"]["checks"]["gamepad cleanup"] = json!(false);
        }
        report["pad"]["force-feedback thread error"] = json!(pad.error);
        if pad.error.is_some() {
            report["rumble"]["checks"]["force-feedback thread healthy"] = json!(false);
        }
        if let Err(e) = run {
            report["error"] = json!(format!("{e:#}"));
        }
        finish(
            &self.desktop.out.join("report.json"),
            report,
            &["input", "rumble"],
        )
    }

    fn input(&self, pad: &mut Pad, phase: &mut Value, stop: &AtomicBool) -> Result<()> {
        let options = &self.desktop;
        let record = Capture::before(options.out.join("input.script"))?;
        let trace = Capture::before(options.out.join("input.trace"))?;
        let mut desktop = start(
            options
                .command()
                .args(["--frames", "36000", "--record"])
                .arg(&record.path)
                .arg("--trace")
                .arg(&trace.path)
                .arg(&self.program),
            phase,
        )?;
        let drive = (|| -> Result<bool> {
            let named = desktop.named(options.timeout, stop)?;
            phase["checks"]["controller 1 named"] = json!(named);
            if named {
                hold(self.hold, stop)?;
                for (changes, _) in STEPS {
                    pad.set(changes)?;
                    hold(self.hold, stop)?;
                }
            }
            Ok(named)
        })();
        let code = desktop.finish(options.timeout)?;
        phase["exit"] = json!(code);
        phase["stderr"] = json!(desktop.lines()?);
        phase["checks"]["clean exit"] = json!(code == 0);
        if drive? {
            inspect_input(
                phase,
                &record.read().context("no fresh input recording")?,
                &trace.read().context("no fresh input trace")?,
            )?;
        }
        Ok(())
    }

    fn rumble(&self, pad: &Pad, phase: &mut Value, stop: &AtomicBool) -> Result<()> {
        let options = &self.desktop;
        let first = pad.feedback().log.len();
        let mut desktop = start(
            options
                .command()
                .arg("--frames")
                .arg(self.rumble_frames.to_string())
                .args(["--cartridge", "--rumble-pak"])
                .arg(&self.rumble_image),
            phase,
        )?;
        let mut vibrating = false;
        let drive = (|| -> Result<()> {
            let named = desktop.named(options.timeout, stop)?;
            phase["checks"]["controller 1 named"] = json!(named);
            let deadline = Deadline::after(options.timeout)?.cancellable(stop);
            while desktop.child.exited()?.is_none() {
                vibrating |= pad.feedback().playing_at_full_strength();
                deadline
                    .pause(Duration::from_millis(10))
                    .context("waiting for rumble run to finish")?;
            }
            Ok(())
        })();
        let code = desktop.finish(options.timeout)?;
        phase["exit"] = json!(code);
        phase["stderr"] = json!(desktop.lines()?);
        phase["checks"]["clean exit"] = json!(code == 0);
        thread::sleep(Duration::from_millis(200)); // allow final stop or erase
        let feedback = pad.feedback();
        inspect_rumble(
            phase,
            &feedback.log[first..],
            vibrating,
            !feedback.vibrating(),
        );
        drive
    }
}

#[cfg(test)]
mod tests;
