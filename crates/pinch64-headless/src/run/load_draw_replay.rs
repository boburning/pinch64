// SPDX-License-Identifier: GPL-3.0-or-later

//! Private same-process checkpoint replay for the load/draw publication window.

use super::{Script, pcm_be};
use pinch64_core::{AudioBatch, ControllerState, IsViewerOutput, PhysicalAddress};
use pinch64_host::{CartridgeField, CartridgeSession, LoadDrawReplayMode};
use sha2::{Digest, Sha256};
use std::ops::Range;
#[cfg(not(feature = "rdp-load-draw-replay-witness"))]
use std::time::Instant;

const WARMUP: u32 = 8;
const SAMPLE: u32 = 72;
// The untimed witness only needs one restored execution per mode.
const ROUNDS: usize = if cfg!(feature = "rdp-load-draw-replay-witness") {
    1
} else {
    3
};

struct Output {
    ticks: u64,
    frame: Option<(u32, u32, Vec<[u8; 4]>)>,
    audio: Vec<AudioBatch>,
    viewer: IsViewerOutput,
}

struct Fingerprint {
    ticks: u64,
    frame: Option<(u32, u32, [u8; 32])>,
    audio: [u8; 32],
    viewer: [u8; 32],
}

impl Output {
    fn fingerprint(self) -> Fingerprint {
        let frame = self.frame.map(|(width, height, rgba)| {
            (width, height, Sha256::digest(rgba.as_flattened()).into())
        });
        let mut audio = Sha256::new();
        for batch in self.audio {
            audio.update(batch.clock_hz.to_le_bytes());
            audio.update(batch.clocks_per_sample.to_le_bytes());
            audio.update([u8::from(batch.incomplete)]);
            audio.update((batch.samples.len() as u64).to_le_bytes());
            audio.update(pcm_be(&batch.samples));
        }
        let mut viewer = Sha256::new();
        viewer.update(self.viewer.dropped.to_le_bytes());
        viewer.update(self.viewer.bytes);
        Fingerprint {
            ticks: self.ticks,
            frame,
            audio: audio.finalize().into(),
            viewer: viewer.finalize().into(),
        }
    }
}

fn request(
    session: &mut CartridgeSession,
    script: Option<&Script>,
    index: u32,
) -> Result<bool, String> {
    let field = u64::from(index);
    let (controller, ports) = script.map_or_else(
        || (ControllerState::default(), [None; 3]),
        |script| (script.state_at(field), script.ports_at(field)),
    );
    match session.run_field_with_controllers(controller, ports) {
        CartridgeField::Field => Ok(true),
        CartridgeField::NoField => Ok(false),
        CartridgeField::Halted(reason) => Err(format!(
            "Load/draw replay halted at request {}: {reason:?}",
            index + 1
        )),
    }
}

fn capture(
    session: &mut CartridgeSession,
    script: Option<&Script>,
    interval: Range<u32>,
) -> Result<Vec<Output>, String> {
    let mut output = Vec::with_capacity(interval.len());
    for index in interval {
        let frame = if request(session, script, index)? {
            let frame = session
                .take_frame()
                .ok_or("Rendered load/draw replay field has no frame")?;
            Some((frame.width, frame.height, frame.rgba))
        } else {
            None
        };
        output.push(Output {
            ticks: session.machine().observe_cpu().time.ticks(),
            frame,
            audio: session.take_audio(),
            viewer: session.take_is_viewer_output(),
        });
    }
    Ok(output)
}

fn compare(
    reference: &[Fingerprint],
    replay: Vec<Output>,
    first: u32,
    name: &str,
) -> Result<(), String> {
    assert_eq!(replay.len(), reference.len());
    for (offset, (expected, actual)) in reference.iter().zip(replay).enumerate() {
        let actual = actual.fingerprint();
        let ticks = expected.ticks == actual.ticks;
        let frame = expected.frame == actual.frame;
        let audio = expected.audio == actual.audio;
        let viewer = expected.viewer == actual.viewer;
        if !(ticks && frame && audio && viewer) {
            return Err(format!(
                "Load/draw replay {name} differs at request {}: ticks={ticks} frame={frame} audio={audio} viewer={viewer}",
                first + offset as u32 + 1,
            ));
        }
    }
    Ok(())
}

fn rdram_digest(session: &CartridgeSession) -> Result<[u8; 32], String> {
    let bytes = if session.hardware().expansion_pak {
        8 * 1024 * 1024
    } else {
        4 * 1024 * 1024
    };
    let rdram = session
        .machine()
        .observe_bytes(PhysicalAddress(0), bytes)
        .ok_or("Load/draw replay could not observe all installed RDRAM")?;
    Ok(Sha256::digest(rdram).into())
}

pub(super) fn run(
    session: &mut CartridgeSession,
    script: Option<&Script>,
    checkpoint_request: u32,
    requested_fields: u32,
) -> Result<(), String> {
    let end = checkpoint_request
        .checked_add(WARMUP + SAMPLE)
        .filter(|&end| end <= requested_fields)
        .ok_or("Load/draw replay window exceeds the requested field count")?;
    let sample_start = checkpoint_request + WARMUP;
    let warmup = checkpoint_request..sample_start;
    let sample = sample_start..end;
    let modes = [
        ("serial", LoadDrawReplayMode::Serial),
        ("joined", LoadDrawReplayMode::Joined),
        (
            "load-without-initial-flush",
            LoadDrawReplayMode::JoinedWithoutInitialFlush,
        ),
    ];
    let modes = if std::env::var_os("PINCH64_RDP_LOAD_DRAW_WITHOUT_INITIAL_FLUSH")
        .is_some_and(|value| value == "1")
    {
        &modes[..]
    } else {
        &modes[..2]
    };

    let device = session.load_draw_replay_device().clone();
    eprintln!("RDP_LOAD_DRAW_DEVICE {device}");
    session.set_load_draw_replay(LoadDrawReplayMode::Serial);
    for index in 0..checkpoint_request {
        request(session, script, index)?;
        session.take_audio();
        session.take_is_viewer_output();
    }
    let checkpoint = session
        .snapshot()
        .ok_or("Load/draw replay checkpoint is pending")?;
    let checkpoint_state = session.machine().state_digest();
    let warm_reference: Vec<_> = capture(session, script, warmup.clone())?
        .into_iter()
        .map(Output::fingerprint)
        .collect();
    let reference: Vec<_> = capture(session, script, sample.clone())?
        .into_iter()
        .map(Output::fingerprint)
        .collect();
    let state_reference = session.machine().state_digest();
    let rdram_reference = rdram_digest(session)?;
    eprintln!(
        "RDP_LOAD_DRAW_REFERENCE checkpoint_request={checkpoint_request} warmup_requests={WARMUP} sample_requests={SAMPLE} final_request={end}"
    );

    for round in 0..ROUNDS {
        for place in 0..modes.len() {
            let (name, mode) = modes[(round + place) % modes.len()];
            session
                .restore(&checkpoint)
                .map_err(|error| error.to_string())?;
            if *session.load_draw_replay_device() != device {
                return Err("Load/draw replay restore changed the renderer or RDRAM mode".into());
            }
            if session.machine().state_digest() != checkpoint_state {
                return Err("Load/draw replay did not restore the canonical checkpoint".into());
            }
            session.set_load_draw_replay(LoadDrawReplayMode::Serial);
            compare(
                &warm_reference,
                capture(session, script, warmup.clone())?,
                checkpoint_request,
                name,
            )?;

            session.set_load_draw_replay(mode);
            // Keep Vulkan restore, warmup, hashing, comparison and logging
            // outside the timed interval. Move, rather than copy, the output
            // that the normal field requests already produce.
            #[cfg(not(feature = "rdp-load-draw-replay-witness"))]
            let started = Instant::now();
            let output = capture(session, script, sample.clone())?;
            #[cfg(not(feature = "rdp-load-draw-replay-witness"))]
            let elapsed = started.elapsed().as_secs_f64();

            compare(&reference, output, sample_start, name)?;
            let machine = session.machine().state_digest() == state_reference;
            let rdram = rdram_digest(session)? == rdram_reference;
            if !(machine && rdram) {
                return Err(format!(
                    "Load/draw replay {name} differs after request {end}: machine={machine} rdram={rdram}"
                ));
            }
            #[cfg(feature = "rdp-load-draw-replay-witness")]
            {
                let joined = session.witnessed_load_draw_replay();
                if joined != (mode != LoadDrawReplayMode::Serial) {
                    return Err(format!(
                        "Load/draw replay {name} has unexpected join witness {joined}"
                    ));
                }
                eprintln!(
                    "RDP_LOAD_DRAW_WITNESS mode={name} round={} order={} requests={SAMPLE} joined={joined}",
                    round + 1,
                    place + 1,
                );
            }
            #[cfg(not(feature = "rdp-load-draw-replay-witness"))]
            eprintln!(
                "RDP_LOAD_DRAW_TIMING mode={name} round={} order={} requests={SAMPLE} seconds={elapsed:.6}",
                round + 1,
                place + 1,
            );
        }
    }
    eprintln!(
        "RDP_LOAD_DRAW_PARITY matched_arms={} warmup_requests={WARMUP} sample_requests={SAMPLE}",
        modes.len() * ROUNDS
    );
    Ok(())
}
