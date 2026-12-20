// SPDX-License-Identifier: GPL-3.0-or-later

//! The Pokémon Snap Station's link to the console: a device in a
//! controller's Pak slot (port 4 at the kiosk) that the game drives with
//! Pak reads and writes. The protocol facts come from public reverse
//! engineering without the kiosk (J. Chambers, 2021): the game probes 0x8000
//! and expects 0x85, and the last byte of each 0xc000 write names a print
//! step. Timing and the busy reply's length are this emulator's choices.

use crate::GuestTime;

/// The block the game probes for the station.
pub(super) const PROBE: usize = 0x8000;
/// The station's probe answer, in every byte of the probe block.
pub(super) const IDENTIFIER: u8 = 0x85;
/// The block whose last data byte carries the print steps.
pub(super) const STEP: usize = 0xc000;
/// The reply that tells the game to wait.
pub(super) const BUSY: u8 = 0x08;
/// Print steps the game writes.
pub(super) const START_DISPLAY: u8 = 0x01;
pub(super) const SHOW_PHOTO: u8 = 0x02;
pub(super) const READY_TO_RESET: u8 = 0x5a;
/// How long the station keeps the game on each photo, in guest ticks:
/// half a second. A real station waits for its printer's capture; Chambers'
/// emulation answers busy for 30 reads, about this long at one read a field.
const PHOTO_HOLD_TICKS: u64 = crate::GUEST_TICKS_PER_SECOND / 2;

/// The station's state, as the game sees it through 0xc000.
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct SnapStation {
    /// The last step the game wrote, which reads back when the station is
    /// not busy.
    step: u8,
    /// When the game last showed a photo. For half a second from then,
    /// 0xc000 reads answer busy while the photo is held on screen.
    shown_at: Option<GuestTime>,
    /// The game wrote the reset step: reads answer busy until the host
    /// resets the console, as the kiosk does.
    reset_requested: bool,
    /// Photos the game has shown since its last display start.
    photos: u8,
    /// Photos the game has shown since the station was inserted, which
    /// tells a host each new one.
    photos_shown: u32,
}

/// What a host sees of a Snap Station.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapStationStatus {
    /// The last print step the game wrote: 0 before any.
    pub step: u8,
    /// Photos shown since the last display start (step 0x01).
    pub photos: u8,
    /// Photos shown since insertion.
    pub photos_shown: u32,
    /// When the game showed the latest photo. The station holds it on
    /// screen for half a second from then.
    pub shown_at: Option<GuestTime>,
    /// The game is ready for the console reset that starts its photo
    /// display.
    pub reset_requested: bool,
}

impl SnapStation {
    /// A station that already took the game through these steps, as it
    /// stays after a console reset.
    pub(super) fn after_reset(step: u8, photos_shown: u32) -> Self {
        Self {
            step,
            photos_shown,
            ..Self::default()
        }
    }

    pub(super) fn status(&self) -> SnapStationStatus {
        SnapStationStatus {
            step: self.step,
            photos: self.photos,
            photos_shown: self.photos_shown,
            shown_at: self.shown_at,
            reset_requested: self.reset_requested,
        }
    }

    /// Fill a read of the block at `offset` made at guest `time`.
    pub(super) fn read(&self, offset: usize, data: &mut [u8], time: GuestTime) {
        data.fill(0);
        match offset {
            PROBE => data.fill(IDENTIFIER),
            STEP => {
                let held = self.shown_at.is_some_and(|shown| {
                    time.ticks() < shown.ticks().saturating_add(PHOTO_HOLD_TICKS)
                });
                let busy = self.reset_requested || held;
                if let Some(last) = data.last_mut() {
                    *last = if busy { BUSY } else { self.step };
                }
            }
            _ => {}
        }
    }

    /// Take a write of the block at `offset` made at guest `time`. Only the
    /// step block's last byte matters.
    pub(super) fn write(&mut self, offset: usize, data: &[u8], time: GuestTime) {
        let (STEP, Some(&step)) = (offset, data.last()) else {
            return;
        };
        self.step = step;
        match step {
            START_DISPLAY => self.photos = 0,
            SHOW_PHOTO => {
                self.photos = self.photos.saturating_add(1);
                self.photos_shown += 1;
                self.shown_at = Some(time);
            }
            READY_TO_RESET => self.reset_requested = true,
            _ => {}
        }
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend([self.step, u8::from(self.reset_requested), self.photos]);
        output.extend(self.photos_shown.to_le_bytes());
        output.push(u8::from(self.shown_at.is_some()));
        output.extend(self.shown_at.unwrap_or_default().ticks().to_le_bytes());
    }
}
