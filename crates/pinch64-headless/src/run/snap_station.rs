// SPDX-License-Identifier: GPL-3.0-or-later

//! The kiosk side of a virtual Snap Station: it resets the console when the
//! game asks and keeps the photos the game shows it.

use std::path::{Path, PathBuf};

use pinch64_core::{ControllerState, GUEST_TICKS_PER_SECOND};
use pinch64_host::CartridgeSession;

/// The station's port, counted from 0: controller 4.
pub const PORT: usize = 3;
/// A photo is captured from the first field that ends this long after the
/// game shows it, halfway through the station's half-second hold.
const CAPTURE_AFTER_TICKS: u64 = GUEST_TICKS_PER_SECOND / 4;

/// What the kiosk did during a run.
#[derive(Default)]
pub struct Kiosk {
    /// Requests before which the console was reset, counted from 0.
    resets: Vec<u32>,
    /// Photos the game has shown, as the station counted them.
    seen: u32,
    /// The photo to capture, numbered from 1, and the guest tick from
    /// which a field shows it.
    pending: Option<(u32, u64)>,
    /// Photos captured and written, by number.
    written: Vec<u32>,
    /// Photos shown but never captured: another came first, or the run
    /// ended within the hold.
    missed: Vec<u32>,
}

/// Plug the station's controller into its port before a request.
pub fn connect(index: u32, ports: &mut [Option<ControllerState>; 4]) -> Result<(), String> {
    if ports[PORT].is_some() {
        return Err(format!(
            "request {index}: the input gives a controller for port 4, which holds the Snap Station"
        ));
    }
    ports[PORT] = Some(ControllerState::default());
    Ok(())
}

impl Kiosk {
    /// Act after request `index`: note photos, capture one from `field`
    /// (the request's scanout as RGB8, with its size) when due, and reset
    /// the console if the game asked. Returns a write failure.
    pub fn after_request(
        &mut self,
        session: &mut CartridgeSession,
        index: u32,
        field: Option<(u32, u32, &[u8])>,
        out: Option<&Path>,
    ) -> Result<(), String> {
        let Some(station) = session.machine().snap_station(PORT) else {
            return Ok(());
        };
        if station.photos_shown > self.seen {
            if let Some((photo, _)) = self.pending.take() {
                self.missed.push(photo);
            }
            self.missed.extend(self.seen + 1..station.photos_shown);
            self.seen = station.photos_shown;
            let shown = station.shown_at.expect("a shown photo has a time");
            self.pending = Some((self.seen, shown.ticks() + CAPTURE_AFTER_TICKS));
        }
        let now = session.machine().observe_cpu().time.ticks();
        if let Some((photo, due)) = self.pending
            && now >= due
            && let Some((width, height, rgb)) = field
        {
            self.pending = None;
            if let Some(dir) = out {
                write_photo(
                    &dir.join(format!("photo-{photo:02}.ppm")),
                    width,
                    height,
                    rgb,
                )?;
            }
            self.written.push(photo);
        }
        if station.reset_requested {
            if let Some((photo, _)) = self.pending.take() {
                self.missed.push(photo);
            }
            session.reset();
            self.resets.push(index + 1);
        }
        Ok(())
    }

    /// Photos still due at the end of the run were missed.
    pub fn finish(&mut self) {
        if let Some((photo, _)) = self.pending.take() {
            self.missed.push(photo);
        }
    }

    pub fn report(&self, session: &CartridgeSession, out: Option<&Path>) -> serde_json::Value {
        let station = session.machine().snap_station(PORT);
        serde_json::json!({
            "port": PORT + 1,
            "step": station.map(|station| station.step),
            "photos_shown": self.seen,
            "photos_captured": self.written,
            "photos_missed": self.missed,
            "resets_before": self.resets,
            "out": out.map(Path::display).map(|dir| dir.to_string()),
        })
    }

    /// Text report lines.
    pub fn lines(&self) -> Vec<String> {
        let list = |photos: &[u32]| {
            if photos.is_empty() {
                "none".to_owned()
            } else {
                photos
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        vec![
            format!(
                "Snap Station photos shown {}, captured {}, missed {}",
                self.seen,
                list(&self.written),
                list(&self.missed)
            ),
            format!("Snap Station resets before requests {}", list(&self.resets)),
        ]
    }
}

fn write_photo(path: &PathBuf, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    ppm.extend_from_slice(rgb);
    std::fs::File::create_new(path)
        .and_then(|mut file| file.write_all(&ppm))
        .map_err(|error| format!("--snap-station-out {}: {error}", path.display()))
}
