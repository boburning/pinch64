// SPDX-License-Identifier: GPL-3.0-or-later

//! Learning the buttons of a connected controller that SDL doesn't know, or
//! that the player set up before.

use super::*;
use pinch64_sdl::layouts::{Capture, Control, Heard, Input, Layout, Layouts};
use sdl3::joystick::Joystick;

pub(super) struct Setup {
    id: JoystickId,
    /// Its raw input arrives only while it is open.
    device: Joystick,
    capture: Capture,
    heard: Heard,
    /// SDL reads the axes after opening the controller, in the next pump.
    settled: bool,
    /// Where the result goes.
    profile: PathBuf,
}

/// What a controller's setup asks for now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupStep {
    /// Can be empty.
    pub name: String,
    /// None once every control was asked for.
    pub control: Option<Control>,
    /// The last input has to be released first.
    pub held: bool,
    /// What the last input did.
    pub heard: Heard,
}

/// Where SDL takes an axis of an open controller to rest.
#[allow(unsafe_code)]
fn initial(id: JoystickId, axis: u8) -> Option<i16> {
    use sdl3::sys::joystick::{SDL_GetJoystickAxisInitialState, SDL_GetJoystickFromID};
    let mut value = 0;
    // SAFETY: SDL checks the pointer, which is null for a controller that
    // isn't open, and writes only to `value`. Setup keeps it open meanwhile.
    unsafe {
        SDL_GetJoystickAxisInitialState(
            SDL_GetJoystickFromID(id.into()),
            i32::from(axis),
            &mut value,
        )
    }
    .then_some(value)
}

impl Setup {
    pub(super) fn open(sdl: &Sdl, id: JoystickId, profile: &Path) -> Option<Self> {
        let device = sdl.joystick().ok()?.open(id).ok()?;
        let rest = (0..device.num_axes())
            .map(|axis| device.axis(axis).unwrap_or(0))
            .collect();
        Some(Self {
            id,
            device,
            capture: Capture::new(rest),
            heard: Heard::Nothing,
            settled: false,
            profile: profile.to_owned(),
        })
    }

    /// Begin to listen, once the first events have come. An axis that already
    /// reads as pushed then isn't: some report an end until they first move,
    /// and SDL doesn't correct that on a controller with only two.
    pub(super) fn settle(&mut self) {
        if std::mem::replace(&mut self.settled, true) {
            return;
        }
        for axis in 0..self.device.num_axes() {
            let value = self.device.axis(axis).unwrap_or(0);
            let axis = axis as u8;
            let rest = initial(self.id, axis).unwrap_or(value);
            self.capture.set_rest(axis, rest);
            self.capture.settle(axis, value);
        }
    }

    fn hear(&mut self, input: Input) {
        if !self.settled {
            return;
        }
        if let Input::Axis(axis, _) = input
            && let Some(rest) = initial(self.id, axis)
        {
            // Many axes read as an end until their first report. SDL
            // corrects that by the time it sends the first motion.
            self.capture.set_rest(axis, rest);
        }
        match self.capture.hear(input) {
            // A release after a refused input leaves the refusal shown.
            Heard::Nothing => {}
            heard => self.heard = heard,
        }
    }

    /// What the last input did.
    pub(super) fn heard(&self) -> Heard {
        self.heard
    }

    /// The control asked for.
    pub(super) fn control(&self) -> Option<Control> {
        self.capture.control()
    }

    /// Go on without the control asked for, if there is one.
    pub(super) fn skip(&mut self) -> bool {
        self.heard = Heard::Nothing;
        self.capture.skip();
        self.capture.control().is_some()
    }

    pub(super) fn finish(&self) -> Option<Layout> {
        self.capture.finish(self.device.guid().raw().data)
    }
}

/// Pass a controller's raw input to its setup, which ends without a
/// result when the controller goes.
pub(super) fn follow(active: &mut Option<Setup>, event: &Event) {
    let Some(setup) = active else {
        return;
    };
    match *event {
        Event::JoyDeviceRemoved { which, .. } if which == setup.id => *active = None,
        Event::JoyButtonDown {
            which, button_idx, ..
        } if which == setup.id => setup.hear(Input::Button(button_idx, true)),
        Event::JoyButtonUp {
            which, button_idx, ..
        } if which == setup.id => setup.hear(Input::Button(button_idx, false)),
        Event::JoyAxisMotion {
            which,
            axis_idx,
            value,
            ..
        } if which == setup.id => setup.hear(Input::Axis(axis_idx, value)),
        Event::JoyHatMotion {
            which,
            hat_idx,
            state,
            ..
        } if which == setup.id => setup.hear(Input::Hat(hat_idx, state.to_raw())),
        _ => {}
    }
}

/// Use layouts that were read or saved. SDL hears about the new ones.
pub(super) fn replace(layouts: &mut Layouts, io: Option<&DesktopIo>, next: Layouts) {
    if let Some(io) = io {
        io.learn(
            next.iter()
                .filter(|layout| !layouts.iter().any(|old| old == *layout)),
        );
    }
    *layouts = next;
}

impl DesktopIo {
    /// Whether the controller being set up again also moves through menus.
    pub(super) fn sets_up_a_port(&self) -> bool {
        self.setup.as_ref().is_some_and(|setup| {
            self.gamepads
                .as_ref()
                .is_some_and(|pads| pads.port_of(setup.id).is_some())
        })
    }

    /// Tell SDL about layouts. A connected controller becomes a gamepad, or
    /// changes its buttons, with the next events.
    pub(super) fn learn<'a>(&self, layouts: impl Iterator<Item = &'a Layout>) {
        let Ok(pads) = self.sdl.gamepad() else {
            return;
        };
        for layout in layouts {
            if let Err(error) = pads.add_mapping(&layout.mapping()) {
                report_error!("controller layout: {error}");
            }
        }
    }
}

impl Player {
    fn begin_setup(
        &mut self,
        profile: &Path,
        find: impl FnOnce(&DesktopIo) -> Option<JoystickId>,
    ) -> bool {
        let output = self.exchange.observation();
        let home = output.phase == Phase::Home && output.pending == Pending::None;
        drop(output);
        let Some(io) = self.sdl.as_mut().filter(|_| home) else {
            return false;
        };
        io.setup = find(io).and_then(|id| Setup::open(&io.sdl, id, profile));
        io.setup.is_some()
    }

    /// Start to set up the controller at `index` of
    /// [`Observation::unknown_controllers`], on Home.
    pub fn set_up_controller(&mut self, profile: &Path, index: usize) -> bool {
        self.begin_setup(profile, |io| io.unknown.get(index).map(|&(id, _)| id))
    }

    /// Start to set up the gamepad on `port` again, on Home, if the player
    /// set it up before.
    pub fn set_up_again(&mut self, profile: &Path, port: usize) -> bool {
        self.was_set_up(port)
            && self.begin_setup(profile, |io| io.gamepads.as_ref()?.pad(port)?.id().ok())
    }

    /// Whether the player set up the kind of gamepad on `port`.
    #[must_use]
    pub fn was_set_up(&self, port: usize) -> bool {
        let guid = || {
            let io = self.sdl.as_ref()?;
            let id = io.gamepads.as_ref()?.pad(port)?.id().ok()?;
            Some(io.sdl.gamepad().ok()?.guid_for_id(id).raw().data)
        };
        guid().is_some_and(|guid| self.layouts.contains(guid))
    }

    /// The setup in progress. It is gone when its controller is.
    #[must_use]
    pub fn controller_setup(&self) -> Option<SetupStep> {
        let setup = self.sdl.as_ref()?.setup.as_ref()?;
        Some(SetupStep {
            name: setup.device.name(),
            control: setup.control(),
            held: setup.capture.is_held(),
            heard: setup.heard(),
        })
    }

    /// Go on without the control asked for.
    pub fn skip_control(&mut self) {
        if let Some(setup) = self.sdl.as_mut().and_then(|io| io.setup.as_mut()) {
            setup.skip();
        }
    }

    pub fn cancel_setup(&mut self) {
        if let Some(io) = &mut self.sdl {
            io.setup = None;
        }
    }

    /// Whether a finished setup has anything to save.
    #[must_use]
    pub fn setup_learned(&self) -> bool {
        self.sdl
            .as_ref()
            .and_then(|io| io.setup.as_ref())
            .is_some_and(|setup| setup.capture.learned())
    }

    /// End the setup and save what it learned. The controller works once
    /// the file is written. On acceptance, wait for
    /// [`Observation::edit_result`] before another edit.
    pub fn finish_setup(&mut self) -> bool {
        let Some(setup) = self.sdl.as_mut().and_then(|io| io.setup.take()) else {
            return false;
        };
        let Some(layout) = setup.finish().filter(|_| self.can_edit_settings()) else {
            return false;
        };
        let old = self.layouts.clone();
        let next = old.with(layout);
        let change = crate::settings::Change::Layouts { old, next };
        self.queue_settings(&setup.profile, change)
    }

    /// Use the layouts that the profile keeps.
    pub(crate) fn set_layouts(&mut self, next: Layouts) {
        replace(&mut self.layouts, self.sdl.as_ref(), next);
    }
}
