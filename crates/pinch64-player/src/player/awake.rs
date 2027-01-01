// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps a Steam Deck's processor fast in a heavy game.
//!
//! The Deck sets its clock by how busy a core is. A game that fills most of
//! each field and sleeps for the rest looks calm, gets a lower clock and is
//! then late in its next heavy stretch. A wait without sleep keeps the clock
//! up. That takes some watts, so only a game that was late does it, for a
//! short time and only on external power.

use super::Action;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// How long to wait awake after the latest late step. Heavy stretches follow
/// one another within seconds.
const HOLD: Duration = Duration::from_secs(10);
/// How long external power is taken to last. To look asks the firmware, which
/// takes a moment, so a wait begins with it and not a step that is late.
const LOOK: Duration = Duration::from_secs(1);
/// The two models of the Steam Deck, as their firmware names them.
const DECKS: [&str; 2] = ["Jupiter", "Galileo"];

pub(super) struct Awake {
    /// Where the system describes its devices, on a Steam Deck.
    devices: Option<PathBuf>,
    /// External power at the latest look, and when that was.
    power: Option<(bool, Instant)>,
    late: Option<Instant>,
}

impl Awake {
    pub(super) fn new() -> Self {
        Self::with(Path::new("/sys/class"))
    }

    pub(super) fn with(devices: &Path) -> Self {
        let model = fs::read_to_string(devices.join("dmi/id/product_name"));
        let deck = model.is_ok_and(|model| DECKS.contains(&model.trim()));
        Self {
            devices: deck.then(|| devices.into()),
            power: None,
            late: None,
        }
    }

    /// A step at ordinary speed ended late.
    pub(super) fn late(&mut self, now: Instant) {
        self.late = Some(now);
    }

    /// Whether a wait that begins now is without sleep.
    pub(super) fn holds(&mut self, now: Instant) -> bool {
        let within = |at: Instant, time| now.saturating_duration_since(at) < time;
        let Some(devices) = &self.devices else {
            return false;
        };
        if !self.late.is_some_and(|late| within(late, HOLD)) {
            return false;
        }
        match self.power {
            Some((external, at)) if within(at, LOOK) => external,
            _ => {
                let external = has_external_power(devices);
                self.power = Some((external, now));
                external
            }
        }
    }
}

fn has_external_power(devices: &Path) -> bool {
    let Ok(supplies) = fs::read_dir(devices.join("power_supply")) else {
        return false;
    };
    supplies.flatten().any(|supply| {
        let says = |name: &str, value: &str| {
            fs::read_to_string(supply.path().join(name)).is_ok_and(|text| text.trim() == value)
        };
        says("type", "Mains") && says("online", "1")
    })
}

/// [`Receiver::recv_timeout`] up to a deadline, without sleep.
pub(super) fn receive(
    requests: &Receiver<Action>,
    deadline: Instant,
) -> Result<Action, RecvTimeoutError> {
    loop {
        match requests.try_recv() {
            Ok(action) => return Ok(action),
            Err(TryRecvError::Disconnected) => return Err(RecvTimeoutError::Disconnected),
            Err(TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            return Err(RecvTimeoutError::Timeout);
        }
        for _ in 0..32 {
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::mpsc;

    pub(in super::super) fn device(
        model: &str,
        supplies: &[(&str, &str, &str)],
    ) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{text}\n")).unwrap();
        };
        write("dmi/id/product_name", model);
        for (name, kind, online) in supplies {
            write(&format!("power_supply/{name}/type"), kind);
            write(&format!("power_supply/{name}/online"), online);
        }
        root
    }

    #[test]
    fn a_plugged_in_deck_stays_awake_for_a_while_after_a_late_step() {
        for model in DECKS {
            let root = device(model, &[("BAT1", "Battery", "1"), ("ACAD", "Mains", "1")]);
            let mut awake = Awake::with(root.path());
            let start = Instant::now();
            assert!(!awake.holds(start));
            awake.late(start);
            assert!(awake.holds(start));
            assert!(awake.holds(start + HOLD - Duration::from_millis(1)));
            assert!(!awake.holds(start + HOLD));
            awake.late(start + HOLD / 2);
            assert!(awake.holds(start + HOLD));
        }
    }

    #[test]
    fn nothing_else_stays_awake() {
        let power = ("ACAD", "Mains", "1");
        for root in [
            device(
                "Jupiter",
                &[("BAT1", "Battery", "1"), ("ACAD", "Mains", "0")],
            ),
            device("Jupiter", &[("BAT1", "Battery", "1")]),
            device("Jupiter", &[]),
            device("Another computer", &[power]),
            tempfile::tempdir().unwrap(),
        ] {
            let mut awake = Awake::with(root.path());
            let start = Instant::now();
            awake.late(start);
            assert!(!awake.holds(start));
        }
    }

    #[test]
    fn a_change_of_power_counts_within_a_second() {
        let root = device("Galileo", &[("ACAD", "Mains", "1")]);
        let online = root.path().join("power_supply/ACAD/online");
        let mut awake = Awake::with(root.path());
        let start = Instant::now();
        awake.late(start);
        assert!(awake.holds(start));
        for (after, text, holds) in [(LOOK, "0\n", false), (2 * LOOK, "1\n", true)] {
            fs::write(&online, text).unwrap();
            // A late step just before does not put off the look.
            awake.late(start + after - Duration::from_millis(1));
            assert_eq!(awake.holds(start + after), holds);
        }
    }

    #[test]
    fn a_wait_without_sleep_ends_with_a_request_or_at_its_deadline() {
        let (sender, requests) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_millis(5);
        let ended = receive(&requests, deadline);
        assert!(matches!(ended, Err(RecvTimeoutError::Timeout)));
        assert!(Instant::now() >= deadline);

        let never = Instant::now() + Duration::from_secs(600);
        sender.send(Action::Pause).unwrap();
        assert!(matches!(receive(&requests, never), Ok(Action::Pause)));
        drop(sender);
        let ended = receive(&requests, never);
        assert!(matches!(ended, Err(RecvTimeoutError::Disconnected)));
    }
}
