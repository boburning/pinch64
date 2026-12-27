// SPDX-License-Identifier: GPL-3.0-or-later

//! Button layouts that a player sets up for controllers SDL doesn't know.
//!
//! [`Capture`] asks for one N64 control after another and learns which raw
//! button, axis or hat gives it. A finished [`Layout`] becomes an SDL gamepad
//! mapping, so that the controller works as any other gamepad does.

use crate::bindings::SettingsFile;
use pinch64_host::WriteStateError;
use std::io::{self, Read};
use std::path::Path;

const SETTINGS: SettingsFile = SettingsFile {
    name: "controllers.bin",
    kind: "controller layout",
    header: *b"P64LAY\x01",
};

/// What a layout can give, in the order it is asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    A,
    B,
    Z,
    Start,
    L,
    R,
    CUp,
    CDown,
    CLeft,
    CRight,
    DUp,
    DDown,
    DLeft,
    DRight,
    /// The left stick, pushed right and then up.
    StickRight,
    StickUp,
    /// Back, which pauses the game and starts shortcuts.
    Back,
}

impl Control {
    pub const ALL: [Self; 17] = [
        Self::A,
        Self::B,
        Self::Z,
        Self::Start,
        Self::L,
        Self::R,
        Self::CUp,
        Self::CDown,
        Self::CLeft,
        Self::CRight,
        Self::DUp,
        Self::DDown,
        Self::DLeft,
        Self::DRight,
        Self::StickRight,
        Self::StickUp,
        Self::Back,
    ];

    fn is_stick(self) -> bool {
        matches!(self, Self::StickRight | Self::StickUp)
    }

    /// The gamepad input that gives this control with the default bindings.
    fn output(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "x",
            Self::Z => "lefttrigger",
            Self::Start => "start",
            Self::L => "leftshoulder",
            Self::R => "rightshoulder",
            Self::CUp => "-righty",
            Self::CDown => "+righty",
            Self::CLeft => "-rightx",
            Self::CRight => "+rightx",
            Self::DUp => "dpup",
            Self::DDown => "dpdown",
            Self::DLeft => "dpleft",
            Self::DRight => "dpright",
            Self::StickRight => "leftx",
            Self::StickUp => "lefty",
            Self::Back => "back",
        }
    }
}

const CONTROLS: usize = Control::ALL.len();

/// How an axis gives a control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Travel {
    /// From its negative end to its positive one.
    Full,
    /// From its positive end to its negative one.
    Reversed,
    /// From the middle to the positive end.
    Positive,
    /// From the middle to the negative end.
    Negative,
}

/// A raw input of a controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Button(u8),
    Axis(u8, Travel),
    /// One direction of a hat, as SDL's bit for it.
    Hat(u8, u8),
}

impl Source {
    /// Whether both can't give a control of their own.
    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Axis(a, first), Self::Axis(b, second)) => {
                a == b
                    && (first == second
                        || [first, second]
                            .iter()
                            .any(|travel| matches!(travel, Travel::Full | Travel::Reversed)))
            }
            _ => self == other,
        }
    }

    /// The input as an SDL mapping spells it.
    fn element(self) -> String {
        match self {
            Self::Button(index) => format!("b{index}"),
            Self::Hat(index, bit) => format!("h{index}.{bit}"),
            Self::Axis(index, Travel::Full) => format!("a{index}"),
            Self::Axis(index, Travel::Reversed) => format!("a{index}~"),
            Self::Axis(index, Travel::Positive) => format!("+a{index}"),
            Self::Axis(index, Travel::Negative) => format!("-a{index}"),
        }
    }

    fn encode(source: Option<Self>) -> [u8; 3] {
        match source {
            None => [0; 3],
            Some(Self::Button(index)) => [1, index, 0],
            Some(Self::Axis(index, travel)) => [2, index, travel as u8],
            Some(Self::Hat(index, bit)) => [3, index, bit],
        }
    }

    fn decode(bytes: [u8; 3]) -> Option<Option<Self>> {
        Some(match bytes {
            [0, 0, 0] => None,
            [1, index, 0] => Some(Self::Button(index)),
            [2, index, travel] => Some(Self::Axis(
                index,
                match travel {
                    0 => Travel::Full,
                    1 => Travel::Reversed,
                    2 => Travel::Positive,
                    3 => Travel::Negative,
                    _ => return None,
                },
            )),
            [3, index, bit @ (1 | 2 | 4 | 8)] if index < 10 => Some(Self::Hat(index, bit)),
            _ => return None,
        })
    }
}

/// The layout of one kind of controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    /// SDL's identifier for this kind of controller.
    pub guid: [u8; 16],
    /// What gives each control, in [`Control::ALL`] order.
    sources: [Option<Source>; CONTROLS],
}

impl Layout {
    fn valid(&self) -> bool {
        let used: Vec<_> = self.sources.iter().flatten().collect();
        !used.is_empty()
            && used
                .iter()
                .enumerate()
                .all(|(index, a)| used[..index].iter().all(|b| !a.overlaps(**b)))
            && Control::ALL
                .iter()
                .zip(&self.sources)
                .all(|(control, source)| {
                    !control.is_stick()
                        || matches!(
                            source,
                            None | Some(Source::Axis(_, Travel::Full | Travel::Reversed))
                        )
                })
    }

    /// The layout as a mapping for SDL. The name `*` keeps the controller's.
    #[must_use]
    pub fn mapping(&self) -> String {
        let mut text: String = self.guid.iter().map(|byte| format!("{byte:02x}")).collect();
        text.push_str(",*,");
        for (control, source) in Control::ALL.iter().zip(&self.sources) {
            if let Some(source) = source {
                text.push_str(&format!("{}:{},", control.output(), source.element()));
            }
        }
        // The outputs are places. Without this, SDL reads them as a GameCube
        // controller's labels where it knows one, and moves them.
        text.push_str("hint:!SDL_GAMECONTROLLER_USE_GAMECUBE_LABELS:=1,");
        text
    }
}

/// The layouts kept in a profile, one for each kind of controller.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Layouts(Vec<Layout>);

impl Layouts {
    /// More kinds than anyone connects. The oldest one makes room.
    const MOST: usize = 32;
    const RECORD: usize = 16 + 3 * CONTROLS;

    pub fn load(profile: &Path) -> io::Result<Self> {
        let Some(file) = SETTINGS.open(profile)? else {
            return Ok(Self::default());
        };
        let mut bytes = Vec::new();
        file.take((SETTINGS.header.len() + Self::MOST * Self::RECORD + 1) as u64)
            .read_to_end(&mut bytes)?;
        bytes
            .strip_prefix(&SETTINGS.header)
            .and_then(Self::decode)
            .ok_or_else(|| SETTINGS.invalid())
    }

    /// Replace the layouts if they still match the ones this program read.
    pub fn save(&self, profile: &Path, previous: &Self) -> Result<(), WriteStateError> {
        let mut bytes = Vec::new();
        for layout in &self.0 {
            bytes.extend(layout.guid);
            bytes.extend(layout.sources.into_iter().flat_map(Source::encode));
        }
        SETTINGS.save(profile, &bytes, || Ok(Self::load(profile)? == *previous))
    }

    fn decode(payload: &[u8]) -> Option<Self> {
        let (records, []) = payload.as_chunks::<{ Self::RECORD }>() else {
            return None;
        };
        if records.len() > Self::MOST {
            return None;
        }
        let mut layouts = Vec::new();
        for record in records {
            let (guid, bytes) = record.split_at(16);
            let mut sources = [None; CONTROLS];
            for (source, bytes) in sources.iter_mut().zip(bytes.as_chunks::<3>().0) {
                *source = Source::decode(*bytes)?;
            }
            let layout = Layout {
                guid: guid.try_into().ok()?,
                sources,
            };
            if !layout.valid()
                || layouts
                    .iter()
                    .any(|other: &Layout| other.guid == layout.guid)
            {
                return None;
            }
            layouts.push(layout);
        }
        Some(Self(layouts))
    }

    /// The same layouts with this one added or in place of its old one.
    #[must_use]
    pub fn with(&self, layout: Layout) -> Self {
        let mut layouts = self.0.clone();
        layouts.retain(|other| other.guid != layout.guid);
        if layouts.len() == Self::MOST {
            layouts.remove(0);
        }
        layouts.push(layout);
        Self(layouts)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Layout> {
        self.0.iter()
    }

    #[must_use]
    pub fn contains(&self, guid: [u8; 16]) -> bool {
        self.0.iter().any(|layout| layout.guid == guid)
    }
}

/// A change of a raw input.
#[derive(Clone, Copy, Debug)]
pub enum Input {
    Button(u8, bool),
    Axis(u8, i16),
    /// The hat's directions, as SDL's bits.
    Hat(u8, u8),
}

/// What an input did to a [`Capture`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Heard {
    /// Nothing that shows.
    Nothing,
    /// It gives the control asked for, and has to be released.
    Learned,
    /// It was released, and the next control is asked for.
    Released,
    /// It already gives this other control.
    Used(Control),
    /// The control needs a stick.
    NotStick,
}

/// Travel from rest that counts as pressed, and below which it is released.
/// An adapter can pass an N64 stick's own range on, of which a worn stick
/// reaches about half of what the axis could report.
const PRESSED: i32 = 0x3800;
const RELEASED: i32 = 0x1c00;

/// Asks for every control in turn.
#[derive(Debug)]
pub struct Capture {
    /// Where each axis rests. Many triggers rest at one end.
    rest: Vec<i16>,
    step: usize,
    /// The input that has to be released before the next control.
    held: Option<Source>,
    /// Inputs that say nothing until they are released.
    ignored: Vec<Source>,
    sources: [Option<Source>; CONTROLS],
}

impl Capture {
    #[must_use]
    pub fn new(rest: Vec<i16>) -> Self {
        Self {
            rest,
            step: 0,
            held: None,
            ignored: Vec::new(),
            sources: [None; CONTROLS],
        }
    }

    /// The control asked for, or none at the end.
    #[must_use]
    pub fn control(&self) -> Option<Control> {
        Control::ALL.get(self.step).copied()
    }

    /// Whether the last input has to be released first.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Whether any control was learned.
    #[must_use]
    pub fn learned(&self) -> bool {
        self.sources.iter().any(Option::is_some)
    }

    /// Go on without the control asked for. This also gives up an input that
    /// never comes back to its rest.
    pub fn skip(&mut self) {
        if self.control().is_some() {
            if let Some(held) = self.held.take() {
                self.sources[self.step] = None;
                self.ignored.push(held);
            }
            self.step += 1;
        }
    }

    /// Take an axis as it is. If that is away from its rest, nobody pushed it,
    /// so it says nothing until it was at its rest.
    pub fn settle(&mut self, axis: u8, value: i16) {
        self.ignored.extend(self.pressed(Input::Axis(axis, value)));
    }

    /// Correct where an axis rests, which some controllers tell only once it
    /// moves.
    pub fn set_rest(&mut self, axis: u8, value: i16) {
        if let Some(rest) = self.rest.get_mut(usize::from(axis)) {
            *rest = value;
        }
    }

    pub fn hear(&mut self, input: Input) -> Heard {
        let mut ignored = std::mem::take(&mut self.ignored);
        ignored.retain(|&ignored| match (ignored, input) {
            // This can be a stick's direction, so either way counts.
            (Source::Axis(index, _), Input::Axis(axis, value)) => {
                let rest = self.rest.get(usize::from(axis)).copied().unwrap_or(0);
                index != axis || (i32::from(value) - i32::from(rest)).abs() >= RELEASED
            }
            _ => !self.is_released(ignored, input),
        });
        self.ignored = ignored;
        if let Some(held) = self.held {
            if self.is_released(held, input) {
                self.held = None;
                self.step += 1;
                return Heard::Released;
            }
            return Heard::Nothing;
        }
        let (Some(control), Some(mut source)) = (self.control(), self.pressed(input)) else {
            return Heard::Nothing;
        };
        if self.ignored.iter().any(|ignored| ignored.overlaps(source)) {
            return Heard::Nothing;
        }
        if control.is_stick() {
            // A stick is asked for in its first direction only. SDL counts
            // down as positive.
            source = match source {
                Source::Axis(index, Travel::Positive) => Source::Axis(
                    index,
                    if control == Control::StickUp {
                        Travel::Reversed
                    } else {
                        Travel::Full
                    },
                ),
                Source::Axis(index, Travel::Negative) => Source::Axis(
                    index,
                    if control == Control::StickUp {
                        Travel::Full
                    } else {
                        Travel::Reversed
                    },
                ),
                _ => return Heard::NotStick,
            };
        }
        let used = Control::ALL
            .iter()
            .zip(&self.sources)
            .find(|(_, other)| other.is_some_and(|other| other.overlaps(source)));
        if let Some((&other, _)) = used {
            return Heard::Used(other);
        }
        self.sources[self.step] = Some(source);
        self.held = Some(source);
        Heard::Learned
    }

    fn pressed(&self, input: Input) -> Option<Source> {
        match input {
            Input::Button(index, true) => Some(Source::Button(index)),
            Input::Hat(index, bits @ (1 | 2 | 4 | 8)) => Some(Source::Hat(index, bits)),
            Input::Axis(index, value) => {
                let rest = i32::from(*self.rest.get(usize::from(index))?);
                let travel = i32::from(value) - rest;
                (travel.abs() > PRESSED).then(|| {
                    // An axis that rests at one end uses all of its travel.
                    let whole = rest.abs() > PRESSED;
                    Source::Axis(
                        index,
                        match (whole, travel > 0) {
                            (true, true) => Travel::Full,
                            (true, false) => Travel::Reversed,
                            (false, true) => Travel::Positive,
                            (false, false) => Travel::Negative,
                        },
                    )
                })
            }
            Input::Button(..) | Input::Hat(..) => None,
        }
    }

    fn is_released(&self, held: Source, input: Input) -> bool {
        match (held, input) {
            (Source::Button(held), Input::Button(index, down)) => held == index && !down,
            (Source::Hat(held, bit), Input::Hat(index, bits)) => held == index && bits & bit == 0,
            (Source::Axis(held, travel), Input::Axis(index, value)) => {
                let Some(&rest) = self.rest.get(usize::from(index)) else {
                    return false;
                };
                let travelled = i32::from(value) - i32::from(rest);
                held == index
                    && if self.control().is_some_and(Control::is_stick) {
                        travelled.abs() < RELEASED
                    } else if matches!(travel, Travel::Full | Travel::Positive) {
                        // Some triggers report the middle until they first
                        // move, and then rest at the far end.
                        travelled < RELEASED
                    } else {
                        travelled > -RELEASED
                    }
            }
            _ => false,
        }
    }

    /// The layout, once every control was asked for and at least one learned.
    #[must_use]
    pub fn finish(&self, guid: [u8; 16]) -> Option<Layout> {
        let layout = Layout {
            guid,
            sources: self.sources,
        };
        (self.control().is_none() && layout.valid()).then_some(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::TestProfile;
    use std::fs;

    const GUID: [u8; 16] = [3, 0, 0, 0, 0x34, 0x12, 0, 0, 0x78, 0x56, 0, 0, 0, 1, 0, 0];

    fn press(capture: &mut Capture, button: u8) {
        assert_eq!(capture.hear(Input::Button(button, true)), Heard::Learned);
        assert!(capture.is_held());
        // Another input waits until this one is released.
        assert_eq!(capture.hear(Input::Button(99, true)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Button(button, false)), Heard::Released);
    }

    /// Move an axis there and back to where it rests.
    fn tilt(capture: &mut Capture, axis: u8, to: i16) {
        let rest = capture.rest[usize::from(axis)];
        assert_eq!(capture.hear(Input::Axis(axis, to)), Heard::Learned);
        assert_eq!(capture.hear(Input::Axis(axis, rest)), Heard::Released);
    }

    fn hat(capture: &mut Capture, bit: u8) {
        assert_eq!(capture.hear(Input::Hat(0, bit)), Heard::Learned);
        assert_eq!(capture.hear(Input::Hat(0, 0)), Heard::Released);
    }

    /// An adapter with C on the second stick, a hat and a Z trigger that
    /// rests at its negative end.
    fn adapter() -> Capture {
        let mut capture = Capture::new(vec![300, -200, -32768, 0, 0]);
        press(&mut capture, 1);
        press(&mut capture, 2);
        tilt(&mut capture, 2, 32767);
        press(&mut capture, 9);
        press(&mut capture, 6);
        press(&mut capture, 7);
        tilt(&mut capture, 4, -32768);
        tilt(&mut capture, 4, 32767);
        tilt(&mut capture, 3, -32768);
        tilt(&mut capture, 3, 32767);
        for bit in [1, 4, 8, 2] {
            hat(&mut capture, bit);
        }
        capture
    }

    #[test]
    fn a_whole_controller_becomes_an_sdl_mapping() {
        let mut capture = adapter();
        assert_eq!(capture.control(), Some(Control::StickRight));
        tilt(&mut capture, 0, 32000);
        // This stick reports up as positive, unlike SDL.
        tilt(&mut capture, 1, 32000);
        assert_eq!(capture.finish(GUID), None, "Back wasn't asked for");
        capture.skip();
        let layout = capture.finish(GUID).unwrap();
        assert_eq!(
            layout.mapping(),
            "03000000341200007856000000010000,*,a:b1,x:b2,lefttrigger:a2,start:b9,\
             leftshoulder:b6,rightshoulder:b7,-righty:-a4,+righty:+a4,-rightx:-a3,+rightx:+a3,\
             dpup:h0.1,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,leftx:a0,lefty:a1~,\
             hint:!SDL_GAMECONTROLLER_USE_GAMECUBE_LABELS:=1,"
        );
        capture.skip();
        assert_eq!(capture.hear(Input::Button(1, true)), Heard::Nothing);
    }

    #[test]
    fn an_input_gives_only_one_control_and_a_stick_has_to_be_one() {
        let mut capture = Capture::new(vec![0, 0]);
        press(&mut capture, 0);
        assert_eq!(
            capture.hear(Input::Button(0, true)),
            Heard::Used(Control::A)
        );
        // Small movements and diagonals say nothing.
        assert_eq!(capture.hear(Input::Axis(0, 0x3800)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Axis(7, 32767)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Hat(0, 3)), Heard::Nothing);
        tilt(&mut capture, 0, 32767);
        while capture.control() != Some(Control::StickRight) {
            capture.skip();
        }
        assert_eq!(capture.hear(Input::Button(5, true)), Heard::NotStick);
        // B uses half of this axis, so it can't be the stick.
        assert_eq!(
            capture.hear(Input::Axis(0, -32768)),
            Heard::Used(Control::B)
        );
        tilt(&mut capture, 1, -32768);
        assert!(capture.finish(GUID).is_none());
        // The stick's other direction needs another axis.
        assert_eq!(
            capture.hear(Input::Axis(1, 32767)),
            Heard::Used(Control::StickRight)
        );
        capture.skip();
        capture.skip();
        let mapping = capture.finish(GUID).unwrap().mapping();
        assert!(
            mapping.contains(",*,a:b0,x:+a0,leftx:a1~,hint:"),
            "{mapping}"
        );
    }

    #[test]
    fn a_worn_stick_passed_on_as_it_is_reaches_far_enough() {
        let mut capture = Capture::new(vec![0]);
        while capture.control() != Some(Control::StickRight) {
            capture.skip();
        }
        // 60 of the 80 that a new stick reports, on an axis with 128 steps.
        tilt(&mut capture, 0, 60 * 256);
        assert_eq!(capture.control(), Some(Control::StickUp));
    }

    #[test]
    fn an_axis_can_tell_its_rest_once_it_moves() {
        let mut capture = Capture::new(vec![-32768]);
        capture.set_rest(0, 128);
        capture.set_rest(7, 128);
        assert_eq!(capture.hear(Input::Axis(0, 128)), Heard::Nothing);
        while capture.control() != Some(Control::StickRight) {
            capture.skip();
        }
        tilt(&mut capture, 0, 32767);
        capture.skip();
        capture.skip();
        let mapping = capture.finish(GUID).unwrap().mapping();
        assert!(mapping.contains(",*,leftx:a0,hint:"), "{mapping}");
    }

    #[test]
    fn a_skip_gives_up_an_input_that_stays_held() {
        let mut capture = Capture::new(vec![0]);
        assert_eq!(capture.hear(Input::Axis(0, 32767)), Heard::Learned);
        capture.skip();
        assert!(!capture.is_held() && !capture.learned());
        assert_eq!(capture.control(), Some(Control::B));
        // It doesn't answer for the next control until it was released.
        assert_eq!(capture.hear(Input::Axis(0, 32000)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Button(1, true)), Heard::Learned);
        assert_eq!(capture.hear(Input::Axis(0, 0)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Button(1, false)), Heard::Released);
        assert_eq!(capture.hear(Input::Axis(0, 32767)), Heard::Learned);
    }

    #[test]
    fn axes_that_begin_away_from_their_rest_wait_for_it() {
        let mut capture = Capture::new(vec![0, 0]);
        capture.settle(0, -32768);
        capture.settle(1, -32768);
        assert_eq!(capture.hear(Input::Axis(0, -32768)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Axis(0, 128)), Heard::Nothing);
        assert_eq!(capture.hear(Input::Axis(1, -32768)), Heard::Nothing);
        press(&mut capture, 1);
        tilt(&mut capture, 0, -32768);
        assert_eq!(capture.hear(Input::Axis(1, 128)), Heard::Nothing);
        tilt(&mut capture, 1, -32768);
    }

    #[test]
    fn a_trigger_can_report_its_rest_late() {
        let mut capture = Capture::new(vec![0]);
        assert_eq!(capture.hear(Input::Axis(0, 32767)), Heard::Learned);
        assert_eq!(capture.control(), Some(Control::A), "it is still held");
        assert_eq!(capture.hear(Input::Axis(0, -32768)), Heard::Released);
        assert_eq!(capture.control(), Some(Control::B));
        let mut nothing = Capture::new(Vec::new());
        for _ in Control::ALL {
            nothing.skip();
        }
        assert!(!nothing.learned());
        assert_eq!(nothing.finish(GUID), None);
    }

    fn layout(guid: u8) -> Layout {
        let mut capture = adapter();
        while capture.control().is_some() {
            capture.skip();
        }
        capture.finish([guid; 16]).unwrap()
    }

    #[test]
    fn layouts_are_kept_per_kind_of_controller() {
        let TestProfile(profile) = &TestProfile::new();
        let none = Layouts::load(profile).unwrap();
        assert_eq!(none, Layouts::default());
        let one = none.with(layout(1));
        one.save(profile, &none).unwrap();
        assert_eq!(Layouts::load(profile).unwrap(), one);
        assert!(one.contains([1; 16]) && !one.contains([2; 16]));
        // Setting the same kind up again replaces its layout.
        assert_eq!(one.with(layout(1)), one);
        let stale = none.with(layout(2));
        assert!(matches!(
            stale.save(profile, &none),
            Err(WriteStateError::BeforeReplacement(error))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        let many = (0..=Layouts::MOST as u8).fold(none, |all, guid| all.with(layout(guid)));
        assert_eq!(many.iter().count(), Layouts::MOST);
        assert!(!many.contains([0; 16]));
        many.save(profile, &one).unwrap();
        assert_eq!(Layouts::load(profile).unwrap(), many);
    }

    #[test]
    fn an_unusable_file_is_refused_and_kept() {
        let TestProfile(profile) = &TestProfile::new();
        let path = profile.join(SETTINGS.name);
        let one = Layouts::default().with(layout(1));
        one.save(profile, &Layouts::default()).unwrap();
        let good = fs::read(&path).unwrap();
        let header = SETTINGS.header.len();
        let mut cases = vec![good[..good.len() - 1].to_vec(), Vec::new()];
        // A newer version, an unknown source, the same source twice, a
        // stick that is a button, no source at all, and a kind listed twice.
        for (at, bytes) in [
            (header - 1, &[2][..]),
            (header + 16, &[4, 0, 0]),
            (header + 16, &good[header + 19..header + 22]),
            (header + 16 + 3 * 14, &[1, 50, 0]),
            (header + 16, &[0; 3 * CONTROLS]),
        ] {
            let mut bad = good.clone();
            bad[at..at + bytes.len()].copy_from_slice(bytes);
            cases.push(bad);
        }
        cases.push([&good[..], &good[header..]].concat());
        for bad in cases {
            fs::write(&path, &bad).unwrap();
            assert!(Layouts::load(profile).is_err());
            assert!(one.with(layout(2)).save(profile, &one).is_err());
            assert_eq!(fs::read(&path).unwrap(), bad);
        }
    }
}
