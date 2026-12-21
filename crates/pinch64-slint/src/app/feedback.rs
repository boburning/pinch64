// SPDX-License-Identifier: GPL-3.0-or-later

//! Report the files behind the current observation. Never inspect storage or
//! make the availability of a recovery action depend on its message.

use std::path::Path;

use pinch64_player::{Observation, SaveFault, SaveMedium};
use slint::{ComponentHandle, SharedString};

use super::{copies, recovery};
use crate::{AppWindow, SaveMessages};

// Only a mismatch on progress data proves it changed. The separate
// owner check can also fail on a read error. A clock conflict cannot
// explain why ending the session is blocked.
pub(super) fn progress_changed(view: &Observation) -> bool {
    view.save_failures().any(|(medium, fault)| {
        fault == SaveFault::Conflict
            && !matches!(medium, SaveMedium::Clock | SaveMedium::GameCardOwner)
    })
}

pub(super) fn details(ui: &AppWindow, profile: &Path, view: &Observation) -> SharedString {
    let text = ui.global::<SaveMessages>();
    let mut entries = Vec::new();
    let mut clock = false;
    for (medium, fault) in view.save_failures() {
        let name = match medium {
            SaveMedium::Cartridge => text.get_cartridge(),
            SaveMedium::Card(number) => text.invoke_numbered(number as i32),
            SaveMedium::Clock => {
                clock = true;
                text.get_clock()
            }
            SaveMedium::GameCard => text.get_game_card(),
            SaveMedium::GameCardOwner => text.get_owner(),
            SaveMedium::GameBoy(controller) => text.invoke_game_boy(controller as i32),
        };
        let advice = match fault {
            SaveFault::Conflict if medium == SaveMedium::GameCardOwner => text.get_changed_owner(),
            SaveFault::Conflict => text.get_changed(),
            SaveFault::Full => text.get_full(),
            SaveFault::Unconfirmed => text.get_unconfirmed(),
            SaveFault::Write => text.get_write(),
        };
        let path = recovery::display(&view.save_path(profile, medium));
        entries.push(format!("{name}\n{advice}\n{path}"));
    }

    if entries.is_empty() {
        return text.get_cleared();
    }
    if clock {
        if !view.save_blocked {
            entries.insert(0, text.get_clock_only().to_string());
        }
        entries.push(text.get_clock_retry().to_string());
    }
    if copies::can_end(view) {
        entries.push(text.get_copy_end().to_string());
    } else if view.save_blocked && copies::available(view) {
        entries.push(text.get_copy().to_string());
    }
    entries.join("\n\n").into()
}

#[cfg(all(test, slint_inspection))]
mod tests;
