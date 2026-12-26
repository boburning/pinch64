// SPDX-License-Identifier: GPL-3.0-or-later

use pinch64_core::ControllerState;

/// Shape signed-byte host stick samples for cartridge gameplay, then
/// combine digital keyboard directions. Pass a neutral keyboard when
/// the frontend already combines devices. Never rescale recorded guest
/// samples or diagnostic inputs. The default dead zone is 12 signed
/// stick units. See the cartridge stick range in `pinch64-player/README.md`
/// for the player policy and its hardware references.
pub fn gameplay_input(pad: ControllerState, keyboard: ControllerState) -> ControllerState {
    StickTravel::default().gameplay(pad, keyboard)
}

/// The supported radial dead zone and full-travel thresholds in signed stick units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StickTravel {
    dead: u8,
    full: u8,
}

impl Default for StickTravel {
    fn default() -> Self {
        Self {
            dead: 12,
            full: 127,
        }
    }
}

impl StickTravel {
    pub fn new(dead: u8, full: u8) -> Option<Self> {
        (matches!(dead, 0 | 12 | 24) && matches!(full, 95 | 111 | 127))
            .then_some(Self { dead, full })
    }

    pub fn limits(self) -> [u8; 2] {
        [self.dead, self.full]
    }

    /// Shape the analog stick and combine digital directions. A keyboard axis
    /// at 127 has guest radius 85, and a smaller one that part of it.
    pub fn gameplay(self, mut pad: ControllerState, keyboard: ControllerState) -> ControllerState {
        const MAX: f64 = 85.0;
        let dead = f64::from(self.dead);
        let full = f64::from(self.full);

        // Treat both signed-byte extremes as equal travel before scaling the
        // radius. Preserve the analog stick angle without axial snapping.
        let x = f64::from(pad.x.max(-127));
        let y = f64::from(pad.y.max(-127));
        let radius = (x * x + y * y).sqrt();
        let gain = if radius <= dead {
            0.0
        } else {
            MAX * (radius.min(full) - dead) / ((full - dead) * radius)
        };
        // Keyboard directions keep their strength on held axes before the
        // combined stick is limited to a circle: the full one, or the one of
        // the keys if both axes are theirs.
        let axis = |key: i8, analog: f64| {
            if key == 0 {
                analog * gain
            } else {
                f64::from(key.max(-127)) / 127.0 * MAX
            }
        };
        let reach = if keyboard.x != 0 && keyboard.y != 0 {
            axis(keyboard.x, 0.0).abs().max(axis(keyboard.y, 0.0).abs())
        } else {
            MAX
        };
        let x = axis(keyboard.x, x);
        let y = axis(keyboard.y, y);
        let scale = reach / (x * x + y * y).sqrt().max(reach);
        pad.x = (x * scale).round() as i8;
        pad.y = (y * scale).round() as i8;
        pad.buttons |= keyboard.buttons;
        pad
    }
}

/// Every controller button bit a host may latch or repeat: all reported bits except
/// the reset bit (0x0080) and the reserved bit (0x0040).
pub const LATCHABLE_BUTTONS: u16 = 0xFF3F;

/// Hold assistance for one controller port. A button marked as a toggle
/// latches on a new press and releases on the next one, so the player does
/// not have to keep it held. Other buttons and the stick pass through.
///
/// This is host state. Observe each host sample when it is published, so a
/// press and release between two guest reads still toggles. The guest sees
/// only the resulting buttons at its ordinary sample point.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ButtonLatch {
    toggles: u16,
    latched: u16,
    held: u16,
}

impl ButtonLatch {
    /// A latch for the `toggles` buttons, with none latched. The first
    /// observed sample sets the baseline: a button held in it must be
    /// released before its next press counts.
    pub fn new(toggles: u16) -> Option<Self> {
        (toggles & !LATCHABLE_BUTTONS == 0).then_some(Self {
            toggles,
            latched: 0,
            held: u16::MAX,
        })
    }

    pub fn toggles(self) -> u16 {
        self.toggles
    }

    /// Record the buttons the host devices hold now.
    pub fn observe(&mut self, held: u16) {
        self.latched ^= held & !self.held & self.toggles;
        self.held = held;
    }

    /// Treat `held` as already held, as when a device starts reporting with
    /// buttons down. Those buttons toggle only on their next press.
    pub fn settle(&mut self, held: u16) {
        self.held |= held;
    }

    /// Replace the toggle buttons of a host sample with their latched state.
    pub fn apply(self, mut state: ControllerState) -> ControllerState {
        state.buttons = state.buttons & !self.toggles | self.latched;
        state
    }

    /// Release every latched button, as when gameplay input stops. The
    /// next observed sample sets a new baseline, as after [`Self::new`].
    pub fn release(&mut self) {
        self.latched = 0;
        self.held = u16::MAX;
    }
}

/// Tapping assistance for one controller port. A repeating button that is
/// held reaches the guest as separate presses, so the player does not have
/// to tap it. Other buttons and the stick pass through.
///
/// Apply it once for each guest step. Presses then follow guest time, not
/// host time, and a recording stores their result. As with an ordinary
/// button, letting go and pressing again between two steps isn't seen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ButtonRepeat {
    /// How far each held button is into its cycle, by bit.
    cycles: [Cycle; 16],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Cycle {
    /// Between two presses, not in one.
    gap: bool,
    /// Steps since the press or gap began, at most `ButtonRepeat::STEPS`.
    steps: u8,
    /// The guest read the controller since then.
    read: bool,
}

impl ButtonRepeat {
    /// The fewest steps of a press, and of the gap after it: at most 10
    /// presses a second on a 60 Hz console.
    const STEPS: u8 = 3;

    /// The buttons of the next guest step. A new press shows at once. `read`
    /// says whether the guest read this controller during the previous step.
    /// A press or gap lasts until it was read, so a guest that reads rarely
    /// gets slower presses instead of missing them.
    pub fn apply(
        &mut self,
        repeats: u16,
        read: bool,
        mut state: ControllerState,
    ) -> ControllerState {
        let held = state.buttons & repeats;
        for (bit, cycle) in self.cycles.iter_mut().enumerate() {
            let mask = 1 << bit;
            if held & mask == 0 {
                *cycle = Cycle::default();
                continue;
            }
            cycle.read |= read && cycle.steps > 0;
            if cycle.read && cycle.steps == Self::STEPS {
                *cycle = Cycle {
                    gap: !cycle.gap,
                    ..Cycle::default()
                };
            }
            if cycle.gap {
                state.buttons &= !mask;
            }
            cycle.steps = (cycle.steps + 1).min(Self::STEPS);
        }
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeating_buttons_press_again_while_held() {
        const A: u16 = 0x8000;
        const B: u16 = 0x4000;
        const Z: u16 = 0x2000;
        let mut repeat = ButtonRepeat::default();
        let mut step = |buttons| {
            let sample = ControllerState {
                buttons,
                x: 40,
                y: -3,
            };
            let seen = repeat.apply(A | B, true, sample);
            assert_eq!((seen.x, seen.y), (40, -3));
            seen.buttons
        };
        // A repeats from its first step. Z is an ordinary button.
        let seen: Vec<u16> = (0..12).map(|_| step(A | Z)).collect();
        assert_eq!(
            seen,
            [[A | Z; 3], [Z; 3], [A | Z; 3], [Z; 3]].concat(),
            "three steps pressed, three released"
        );
        // Letting go ends the press, and the next one starts at once, even
        // in the middle of a gap. Each button has its own cycle.
        assert_eq!(step(0), 0);
        assert_eq!((0..4).map(|_| step(A)).collect::<Vec<_>>(), [A, A, A, 0]);
        assert_eq!(step(0), 0);
        assert_eq!(step(A), A);
        assert_eq!(step(A | B), A | B);
        assert_eq!(step(A | B), A | B);
        assert_eq!(step(A | B), B);
    }

    #[test]
    fn a_game_sees_every_repeated_press_however_rarely_it_reads() {
        for every in 3..=12 {
            for first in 0..every {
                let mut repeat = ButtonRepeat::default();
                let held = ControllerState {
                    buttons: 1,
                    ..ControllerState::default()
                };
                let mut read = false;
                let mut reads = Vec::new();
                for step in 0..10 * every {
                    let seen = repeat.apply(1, read, held).buttons;
                    read = step % every == first;
                    if read {
                        reads.push(seen);
                    }
                }
                assert_eq!(reads, [1, 0].repeat(5), "every {every} from {first}");
            }
        }
        // Without a read, the first press stays. One from before it began
        // doesn't count.
        let mut repeat = ButtonRepeat::default();
        let pressed = ControllerState {
            buttons: 1,
            ..ControllerState::default()
        };
        repeat.apply(1, true, ControllerState::default());
        assert_eq!(repeat.apply(1, true, pressed).buttons, 1);
        for _ in 0..20 {
            let held = ControllerState {
                buttons: 1,
                ..ControllerState::default()
            };
            assert_eq!(repeat.apply(1, false, held).buttons, 1);
        }
    }

    #[test]
    fn default_curve_keeps_the_existing_dead_zone_and_range() {
        for ([x, y], [guest_x, guest_y]) in [
            ([0, 12], [0, 0]),
            // A 9-12-15 triangle leaves 3 units beyond the dead zone.
            ([9, 12], [1, 2]),
            ([-128, 0], [-85, 0]),
            ([127, 0], [85, 0]),
            ([127, -128], [60, -60]),
        ] {
            let pad = ControllerState {
                buttons: 0x8000,
                x,
                y,
            };
            assert_eq!(
                gameplay_input(pad, ControllerState::default()),
                ControllerState {
                    buttons: 0x8000,
                    x: guest_x,
                    y: guest_y
                },
            );
        }
    }

    #[test]
    fn keys_tilt_as_far_in_every_direction() {
        let held = |x, y| {
            let keys = ControllerState { buttons: 0, x, y };
            let output = gameplay_input(ControllerState::default(), keys);
            [output.x, output.y]
        };
        assert_eq!(held(127, 0), [85, 0]);
        assert_eq!(held(-127, 127), [-60, 60]);
        assert_eq!(held(0, -60), [0, -40]);
        assert_eq!(held(60, 60), [28, 28]);
    }

    #[test]
    fn tuned_curve_applies_radial_thresholds() {
        let travel = StickTravel::new(24, 95).unwrap();
        for ([x, y], [guest_x, guest_y]) in [
            ([24, 0], [0, 0]),
            ([25, 0], [1, 0]),
            // The 30-40-50 triangle leaves 26 of the 71 effective units.
            ([30, 40], [19, 25]),
            // Both triangles have the same angle and reach full travel.
            ([57, -76], [51, -68]),
            ([60, -80], [51, -68]),
        ] {
            let pad = ControllerState { buttons: 0, x, y };
            let output = travel.gameplay(pad, ControllerState::default());
            assert_eq!([output.x, output.y], [guest_x, guest_y]);
        }
    }

    #[test]
    fn toggles_latch_on_press_and_leave_other_buttons_alone() {
        const A: u16 = 0x8000;
        const B: u16 = 0x4000;
        assert_eq!(ButtonLatch::new(0x0040), None);
        assert_eq!(ButtonLatch::new(0x0080), None);
        let mut latch = ButtonLatch::new(A).unwrap();
        let sample = |buttons| ControllerState {
            buttons,
            x: 40,
            y: -3,
        };

        // A button held when the latch starts doesn't count until released.
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, 0);
        latch.observe(0);
        // A tap between two guest reads latches; the stick passes through.
        latch.observe(A);
        latch.observe(0);
        assert_eq!(latch.apply(sample(0)), sample(A));
        latch.observe(B);
        assert_eq!(latch.apply(sample(B)).buttons, A | B);
        latch.observe(A | B);
        assert_eq!(latch.apply(sample(A | B)).buttons, B);
        latch.observe(0);
        assert_eq!(latch.apply(sample(0)).buttons, 0);

        latch.observe(A);
        latch.release();
        assert_eq!(latch.apply(sample(A)).buttons, 0);
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, 0);
        latch.observe(0);
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, A);
        assert_eq!(latch.toggles(), A);

        // Focus returns while a button is held that was up when it left.
        latch.observe(0);
        latch.release();
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, 0);

        // A device that appears with A down doesn't toggle it.
        latch.observe(0);
        latch.settle(A);
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, 0);
        latch.observe(0);
        latch.observe(A);
        assert_eq!(latch.apply(sample(A)).buttons, A);
    }
}
