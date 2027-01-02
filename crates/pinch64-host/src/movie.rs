// SPDX-License-Identifier: GPL-3.0-or-later

//! Movies: one text file that holds a cartridge run's controller input and
//! what the run produced, so that the run can be shared and verified.
//!
//! ```text
//! pinch64-movie 2
//! core SHA256
//! render off|1|2
//! cartridge save KIND television ntsc|pal|mpal clock no|yes
//! timing NAME VERSION
//! checkpoint REQUEST SHA256
//! program SHA256
//! start boot ...
//! ...controller changes...
//! end N
//! disk-drive IPL_SHA256 [disk DISK_SHA256]
//! disk REQUEST none|DISK_SHA256
//! ...
//! mouse PORT
//! bio-sensor PORT BPM
//! ...
//! voice-unit PORT
//! say REQUEST WORD|none
//! ...
//! pak REQUEST PORT none|rumble|controller SHA256
//! ...
//! cheat XXXXXXXX YYYY
//! gameshark REQUEST
//! ...
//! halt KIND
//! trace
//! REQUEST DIGEST VIDEO AUDIO
//! ...
//! ```
//!
//! - `core` is the recording core's [snapshot schema](pinch64_core::snapshot_schema),
//!   which identifies its sources and features. The state digests in the
//!   trace come from that build.
//! - `render` says whether the run rendered RDP work (`off`) or at which
//!   launch scale. Rendering writes guest memory, so it changes the run.
//! - `cartridge` is what the recording core resolved from the image's
//!   header and its tables: the save board (`none`, `eeprom-BYTES`,
//!   `sram-BYTES` or `flashram-MODEL-BYTES`), the boot television and
//!   whether a Joybus clock is fitted. A later build whose tables resolve
//!   the image differently would run another machine, so a replay
//!   compares this line before the first request.
//! - An optional `timing` line names the [timing profile](TimingProfile)
//!   that the run asked for, by name and rule version. Without the line it
//!   is `exact 1`, which has no other spelling. Another profile gives the
//!   guest other timing, so a replay compares it before boot. A run that
//!   asks for another profile still boots on the exact one, and changes at
//!   a place that the guest alone decides.
//! - A movie with the checkpoint marker also names the first request and
//!   SHA-256 of a separately supplied cartridge state. The boot lines still
//!   bind the console and media into which it is restored. Inputs, trace and
//!   end retain absolute request numbers. No state bytes travel in a movie.
//! - The lines from `program` to `end` are a [controller script](crate::script)
//!   in the recording format. It must name the program, declare a cartridge
//!   `start boot` and give the exclusive end `N`, which is at
//!   least 1. The start line binds the memory choices, the save, the
//!   cartridge clock and the controller accessories at boot by content.
//!   A console booted with a 64DD and no cartridge names its boot disk as
//!   the program, or its IPL without a disk, and its `cartridge` line has no
//!   save board and no clock.
//! - An optional `disk-drive` line says that a 64DD was attached at boot,
//!   with the IPL of that SHA-256 and, if named, the disk of that SHA-256
//!   (its [`DiskImage`](pinch64_core::DiskImage) digest) inserted. Each
//!   `disk` line that follows is a disk change before request `REQUEST`
//!   (below `N`): an eject (`none`) or the insertion of the disk of that
//!   SHA-256, as the guest left it if a disk of that SHA-256 was taken out
//!   earlier in the run. Requests never decrease from line to line, changes
//!   in one request happen in file order, and each eject finds a disk in
//!   the drive and each insertion an empty drive.
//! - An optional `mouse` line says that an N64 Mouse was plugged into
//!   controller `PORT` (1 to 4) at boot. The script's entries for that port
//!   are the mouse's buttons and motion. Each optional `bio-sensor` line
//!   says that a Bio Sensor beating `BPM` times a minute of guest time was
//!   in the Pak slot of controller `PORT` at boot; lines come in port
//!   order. The start line puts no Pak in those ports, no `pak` line names
//!   the mouse's port, and the mouse, the sensors and the voice unit hold
//!   different ports.
//! - An optional `voice-unit` line says that a Voice Recognition Unit was
//!   plugged into controller `PORT` (2 to 4) at boot, where the start line
//!   puts no Pak. Each `say` line that
//!   follows is an utterance said to the unit before request `REQUEST`
//!   (below `N`): dictionary word `WORD`, counted from 0 in the order the
//!   game loaded them, or `none` for speech that matches no word. Requests
//!   increase from line to line. A replay says each one at its request.
//! - Each optional `pak` line is a Pak change that took effect before
//!   request `REQUEST` (below `N`) on controller `PORT` (1 to 4, not the
//!   unit's or the mouse's): a removal,
//!   a Rumble Pak insertion or the insertion of a Controller Pak with
//!   contents of that SHA-256. Lines are ordered by request, then port, with
//!   at most one per port and request.
//! - Optional `cheat` lines are the run's [cheat codes](crate::cheats), one
//!   per line in the order they apply, in uppercase hexadecimal. They are
//!   checked against the RDRAM size on the start line. The run applied
//!   them before every request while the game had the VI enabled (boot-time
//!   codes once per boot), and a replay applies the same codes.
//! - Optional `gameshark REQUEST` lines, in increasing request order and
//!   only with `cheat` lines, name the requests before which the GameShark
//!   button was held, so the button codes applied there.
//! - An optional `halt` line says that the run halted during its last
//!   request, `N - 1`, and names the halt's kind in lowercase letters,
//!   digits and underscores. That request's row is still in the trace.
//! - The trace has one [row](crate::trace_line) per request from zero or
//!   the checkpoint through the request just before the exclusive end.
//!
//! The file holds no image, save or accessory bytes. A replay supplies
//! them, and the start line refuses others.

pub mod verify;

use crate::cheats::Cheats;
use crate::script::{Script, Start};
use pinch64_core::{CartridgeImage, FlashModel, SaveDevice, Television, TimingProfile, Utterance};

/// The first line of a version 2 movie.
pub const HEADER: &str = "pinch64-movie 2";
/// Only new Transfer Pak starts need this marker. Older desktop players
/// then report a version mismatch before trying to parse the script.
pub const TRANSFER_HEADER: &str = "pinch64-movie 2 transfer-restart";
const CHECKPOINT_HEADER: &str = "pinch64-movie 2 checkpoint";

/// Identity of an external cartridge state, restored before this request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub request: u32,
    pub sha256: String,
}

/// Version 1 had no `cartridge` line.
const VERSION_1: &str = "pinch64-movie 1";
/// The line between the controller script and the trace rows.
const TRACE: &str = "trace";

/// Whether and at which launch scale a run rendered RDP work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Render {
    Off,
    /// paraLLEl-RDP at this launch scale, 1 or 2.
    Scale(u32),
}

impl std::fmt::Display for Render {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Off => write!(f, "off"),
            Self::Scale(scale) => write!(f, "{scale}"),
        }
    }
}

/// What the core resolved from a cartridge image before boot. The save
/// board comes from a homebrew declaration or the core's header-hint table,
/// so a table update can change it for the same image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cartridge {
    /// The save board's device and capacity in bytes, if the image has one.
    pub save: Option<(SaveDevice, usize)>,
    /// The effective boot television.
    pub television: Television,
    /// Whether a Joybus real-time clock is fitted.
    pub clock: bool,
}

impl Cartridge {
    /// What the running core resolves for `image`.
    pub fn of(image: &CartridgeImage) -> Self {
        Self {
            save: image.save_board().map(|board| (board.device, board.bytes)),
            television: image.boot_television().console(),
            clock: image.has_joybus_clock(),
        }
    }

    /// The line for a console booted with a 64DD and no cartridge: no save
    /// board and no clock, on the television the console booted with.
    pub fn disk_drive_alone(television: Television) -> Self {
        Self {
            save: None,
            television,
            clock: false,
        }
    }

    /// Parse a `cartridge` line, which must be in the form [`Display`]
    /// writes, so that one value has one spelling.
    ///
    /// [`Display`]: std::fmt::Display
    fn parse(line: &str) -> Option<Self> {
        let words: Vec<&str> = line.split(' ').take(8).collect();
        let [
            "cartridge",
            "save",
            save,
            "television",
            television,
            "clock",
            clock,
        ] = words[..]
        else {
            return None;
        };
        let bytes = |text: &str| text.parse::<usize>().ok().filter(|&bytes| bytes > 0);
        let save = match save.split('-').take(4).collect::<Vec<_>>()[..] {
            ["none"] => None,
            ["eeprom", count] => Some((SaveDevice::Eeprom, bytes(count)?)),
            ["sram", count] => Some((SaveDevice::Sram, bytes(count)?)),
            ["flashram", "matsushita", count] => {
                Some((SaveDevice::FlashRam(FlashModel::Matsushita), bytes(count)?))
            }
            ["flashram", "mx29l1100", count] => {
                Some((SaveDevice::FlashRam(FlashModel::Mx29l1100), bytes(count)?))
            }
            _ => return None,
        };
        let television = match television {
            "ntsc" => Television::Ntsc,
            "pal" => Television::Pal,
            "mpal" => Television::Mpal,
            _ => return None,
        };
        let clock = match clock {
            "no" => false,
            "yes" => true,
            _ => return None,
        };
        let cartridge = Self {
            save,
            television,
            clock,
        };
        (cartridge.to_string() == line).then_some(cartridge)
    }
}

impl std::fmt::Display for Cartridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cartridge save ")?;
        match self.save {
            None => write!(f, "none"),
            Some((SaveDevice::Eeprom, bytes)) => write!(f, "eeprom-{bytes}"),
            Some((SaveDevice::Sram, bytes)) => write!(f, "sram-{bytes}"),
            Some((SaveDevice::FlashRam(FlashModel::Matsushita), bytes)) => {
                write!(f, "flashram-matsushita-{bytes}")
            }
            Some((SaveDevice::FlashRam(FlashModel::Mx29l1100), bytes)) => {
                write!(f, "flashram-mx29l1100-{bytes}")
            }
        }?;
        let television = self.television.name();
        let clock = if self.clock { "yes" } else { "no" };
        write!(f, " television {television} clock {clock}")
    }
}

/// The name and rule version of the timing profile a run asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub name: String,
    pub version: u8,
}

impl Timing {
    pub fn of(profile: &TimingProfile) -> Self {
        Self {
            name: profile.name.to_owned(),
            version: profile.version,
        }
    }

    /// Whether this is the profile of a movie without a `timing` line.
    fn is_implied(&self) -> bool {
        *self == Self::default()
    }

    fn parse(line: &str) -> Option<Self> {
        let (name, version) = line.strip_prefix("timing ")?.split_once(' ')?;
        let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase());
        let timing = Self {
            name: named.then(|| name.to_owned())?,
            version: decimal(version).filter(|&version| version > 0)?,
        };
        (!timing.is_implied()).then_some(timing)
    }
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            name: "exact".to_owned(),
            version: 1,
        }
    }
}

impl std::fmt::Display for Timing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

/// What a Pak change put in its slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PakSlot {
    /// The slot was emptied.
    Empty,
    Rumble,
    /// A Controller Pak with contents of this SHA-256.
    Controller(String),
}

/// A Pak change that took effect before `request` on controller `port`,
/// counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PakEvent {
    pub request: u32,
    pub port: u8,
    pub slot: PakSlot,
}

impl std::fmt::Display for PakEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "pak {} {} ", self.request, self.port)?;
        match &self.slot {
            PakSlot::Empty => write!(f, "none"),
            PakSlot::Rumble => write!(f, "rumble"),
            PakSlot::Controller(sha256) => write!(f, "controller {sha256}"),
        }
    }
}

impl PakEvent {
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.strip_prefix("pak ")?.split(' ');
        let digits = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
        let request = words.next().filter(|word| digits(word))?.parse().ok()?;
        let port: u8 = words.next().filter(|word| digits(word))?.parse().ok()?;
        if !(1..=4).contains(&port) {
            return None;
        }
        let slot = match (words.next()?, words.next()) {
            ("none", None) => PakSlot::Empty,
            ("rumble", None) => PakSlot::Rumble,
            ("controller", Some(sha256)) if crate::is_sha256(sha256) => {
                PakSlot::Controller(sha256.to_owned())
            }
            _ => return None,
        };
        words.next().is_none().then_some(Self {
            request,
            port,
            slot,
        })
    }
}

/// A 64DD attached at boot: its IPL and the disk inserted at boot, each by
/// SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskDrive {
    pub ipl: String,
    pub disk: Option<String>,
}

impl std::fmt::Display for DiskDrive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "disk-drive {}", self.ipl)?;
        if let Some(disk) = &self.disk {
            write!(f, " disk {disk}")?;
        }
        Ok(())
    }
}

impl DiskDrive {
    fn parse(line: &str) -> Option<Self> {
        let words: Vec<&str> = line
            .strip_prefix("disk-drive ")?
            .split(' ')
            .take(4)
            .collect();
        let (ipl, disk) = match words[..] {
            [ipl] => (ipl, None),
            [ipl, "disk", disk] if crate::is_sha256(disk) => (ipl, Some(disk.to_owned())),
            _ => return None,
        };
        crate::is_sha256(ipl).then(|| Self {
            ipl: ipl.to_owned(),
            disk,
        })
    }
}

/// A 64DD disk change before `request`: an eject (`None`) or the insertion
/// of the disk of this SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskEvent {
    pub request: u32,
    pub disk: Option<String>,
}

impl std::fmt::Display for DiskEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "disk {} {}",
            self.request,
            self.disk.as_deref().unwrap_or("none")
        )
    }
}

impl DiskEvent {
    fn parse(line: &str) -> Option<Self> {
        let (request, disk) = line.strip_prefix("disk ")?.split_once(' ')?;
        let request = decimal(request)?;
        let disk = match disk {
            "none" => None,
            disk if crate::is_sha256(disk) => Some(disk.to_owned()),
            _ => return None,
        };
        Some(Self { request, disk })
    }
}

/// A Bio Sensor in the Pak slot of controller `port` (1 to 4) at boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BioSensor {
    pub port: u8,
    pub beats_per_minute: u16,
}

impl std::fmt::Display for BioSensor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "bio-sensor {} {}", self.port, self.beats_per_minute)
    }
}

impl BioSensor {
    fn parse(line: &str) -> Option<Self> {
        let (port, rate) = line.strip_prefix("bio-sensor ")?.split_once(' ')?;
        let port = decimal::<u8>(port).filter(|port| (1..=4).contains(port))?;
        Some(Self {
            port,
            beats_per_minute: decimal(rate)?,
        })
    }
}

/// Controller-port devices fitted at boot that the start line cannot name:
/// an N64 Mouse in controller `mouse` (1 to 4) and Bio Sensors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Devices {
    pub mouse: Option<u8>,
    pub bio_sensors: Vec<BioSensor>,
}

/// An utterance said to the Voice Recognition Unit before `request`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SayEvent {
    pub request: u32,
    pub utterance: Utterance,
}

impl std::fmt::Display for SayEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "say {} ", self.request)?;
        match self.utterance {
            Utterance::Word(word) => write!(f, "{word}"),
            Utterance::Unmatched => write!(f, "none"),
        }
    }
}

impl SayEvent {
    fn parse(line: &str) -> Option<Self> {
        let (request, word) = line.strip_prefix("say ")?.split_once(' ')?;
        let request = decimal(request)?;
        let utterance = match word {
            "none" => Utterance::Unmatched,
            word => Utterance::Word(decimal(word)?),
        };
        Some(Self { request, utterance })
    }
}

/// A Voice Recognition Unit plugged in at boot and what was said to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceUnit {
    /// The controller port, counted from 1: 2, 3 or 4.
    pub port: u8,
    /// The utterances, in request order.
    pub said: Vec<SayEvent>,
}

/// A decimal number in its one spelling: digits without a sign or
/// leading zeros.
fn decimal<T: std::str::FromStr + ToString>(word: &str) -> Option<T> {
    let value: T = word
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| word.parse().ok())??;
    (value.to_string() == word).then_some(value)
}

/// The kinds of line between the controller script and `trace`, in the
/// order they come.
const SECTIONS: [&str; 10] = [
    "disk-drive",
    "disk",
    "mouse",
    "bio-sensor",
    "voice-unit",
    "say",
    "pak",
    "cheat",
    "gameshark",
    "halt",
];

/// A parsed movie. The script and every row have been checked.
#[derive(Debug)]
pub struct Movie {
    core: String,
    render: Render,
    cartridge: Cartridge,
    timing: Timing,
    checkpoint: Option<Checkpoint>,
    script_text: String,
    script: Script,
    drive: Option<DiskDrive>,
    disks: Vec<DiskEvent>,
    devices: Devices,
    voice: Option<VoiceUnit>,
    paks: Vec<PakEvent>,
    cheats: Option<Cheats>,
    presses: Vec<u32>,
    halt: Option<String>,
    trace: Vec<String>,
}

/// The cheat lines of a movie: the codes and the requests before which
/// the GameShark button was held.
#[derive(Clone, Copy, Debug, Default)]
pub struct CheatParts<'a> {
    pub cheats: Option<&'a Cheats>,
    pub presses: &'a [u32],
}

/// The 64DD lines of a movie: the drive at boot and its disk changes.
#[derive(Clone, Copy, Debug, Default)]
pub struct DriveParts<'a> {
    pub drive: Option<&'a DiskDrive>,
    pub disks: &'a [DiskEvent],
}

impl Movie {
    /// Assemble a movie from a recorded script and its trace rows. The
    /// parts use the same checks as [`Movie::parse`]. The start selects
    /// the header when writing the movie.
    /// Each argument is a part of the file, in file order.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        core: &[u8; 32],
        render: Render,
        cartridge: Cartridge,
        timing: &Timing,
        checkpoint: Option<&Checkpoint>,
        script_text: &str,
        drive: DriveParts<'_>,
        devices: &Devices,
        voice: Option<&VoiceUnit>,
        paks: &[PakEvent],
        cheats: CheatParts<'_>,
        halt: Option<&str>,
        trace: &[String],
    ) -> Result<Self, String> {
        let core: String = core.iter().map(|byte| format!("{byte:02x}")).collect();
        if checkpoint.is_some_and(|point| !crate::is_sha256(&point.sha256)) {
            return Err("expected a checkpoint SHA256".into());
        }
        let mut text = head(HEADER, &core, render, cartridge, timing, checkpoint);
        text.push_str(script_text);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        push_tail(&mut text, drive, devices, voice, paks, cheats, halt, trace);
        Self::from_text(&text)
    }

    /// Parse a movie, or say which line is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let movie = Self::from_text(text)?;
        if text.lines().next() != Some(movie.header()) {
            return Err(format!("this start requires `{}`", movie.header()));
        }
        Ok(movie)
    }

    fn from_text(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().peekable();
        let first = lines.next();
        if first == Some(VERSION_1) {
            return Err(format!(
                "this is a version 1 movie, which does not record the cartridge's save board, television or clock; record the run again to make a `{HEADER}` file"
            ));
        }
        if !matches!(first, Some(HEADER | TRANSFER_HEADER | CHECKPOINT_HEADER)) {
            return Err(format!("the first line is not `{HEADER}`"));
        }
        let core = lines
            .next()
            .and_then(|line| line.strip_prefix("core "))
            .filter(|hex| crate::is_sha256(hex))
            .ok_or("line 2 is not `core` and 64 lowercase hexadecimal digits")?
            .to_owned();
        let render = match lines.next().and_then(|line| line.strip_prefix("render ")) {
            Some("off") => Render::Off,
            Some("1") => Render::Scale(1),
            Some("2") => Render::Scale(2),
            _ => return Err("line 3 is not `render off`, `render 1` or `render 2`".to_owned()),
        };
        let cartridge = lines.next().and_then(Cartridge::parse).ok_or(
            "line 4 is not `cartridge save none|eeprom-BYTES|sram-BYTES|flashram-MODEL-BYTES television ntsc|pal|mpal clock no|yes`",
        )?;
        let timing = match lines.next_if(|line| line.starts_with("timing ")) {
            Some(line) => Some(Timing::parse(line).ok_or(
                "line 5 is not `timing NAME VERSION`, or it names `exact 1`, which a movie leaves out",
            )?),
            None => None,
        };
        let mut first_script_line = if timing.is_some() { 6 } else { 5 };
        let checkpoint = if let Some(line) = lines.next_if(|line| line.starts_with("checkpoint ")) {
            let bad = "expected checkpoint REQUEST SHA256";
            let (request, sha256) = line["checkpoint ".len()..].split_once(' ').ok_or(bad)?;
            if !crate::is_sha256(sha256) {
                return Err(bad.into());
            }
            first_script_line += 1;
            Some(Checkpoint {
                request: decimal(request).ok_or(bad)?,
                sha256: sha256.into(),
            })
        } else {
            None
        };
        let start = checkpoint.as_ref().map_or(0, |point| point.request);
        let mut script_text = String::new();
        let mut drive: Option<DiskDrive> = None;
        let mut disks = Vec::new();
        let mut devices = Devices::default();
        let mut voice: Option<VoiceUnit> = None;
        let mut paks = Vec::new();
        let mut cheat_lines: Vec<String> = Vec::new();
        let mut presses: Vec<u32> = Vec::new();
        // The file line of the first `cheat` line; the lines are contiguous.
        let mut first_cheat = 0;
        let mut halt = None;
        let mut found_trace = false;
        // After the script come `disk-drive`, `disk`, `mouse`, `bio-sensor`,
        // `voice-unit`, `say`, `pak`, `cheat`, `gameshark` and `halt` lines, in that order, then `trace`. Once one of them has come, every
        // later line until `trace` is one of them.
        let mut section = None;
        for (index, line) in lines.by_ref().enumerate() {
            let number = index + first_script_line;
            if line == TRACE {
                found_trace = true;
                break;
            }
            if halt.is_some() {
                return Err(format!("line {number}: only `{TRACE}` follows `halt`"));
            }
            let kind = SECTIONS.iter().position(|name| {
                line.strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with(' '))
            });
            let Some(kind) = kind else {
                if section.is_some() {
                    return Err(format!(
                        "line {number}: expected a `disk-drive`, `disk`, `mouse`, `bio-sensor`, `voice-unit`, `say`, `pak`, `cheat`, `gameshark` or `halt` line, or `{TRACE}`"
                    ));
                }
                script_text.push_str(line);
                script_text.push('\n');
                continue;
            };
            if section.is_some_and(|section| kind < section)
                || (kind == 0 && drive.is_some())
                || (kind == 2 && devices.mouse.is_some())
                || (kind == 4 && voice.is_some())
            {
                return Err(format!(
                    "line {number}: `{}` lines come after the controller script in the order `disk-drive`, `disk`, `mouse`, `bio-sensor`, `voice-unit`, `say`, `pak`, `cheat`, `gameshark`, `halt`, and there is at most one `disk-drive`, `mouse` and `voice-unit` line",
                    SECTIONS[kind]
                ));
            }
            section = Some(kind);
            let expected = |what: &str| format!("line {number}: expected `{what}`");
            match kind {
                0 => {
                    drive = Some(
                        DiskDrive::parse(line)
                            .ok_or_else(|| expected("disk-drive IPL_SHA256 [disk DISK_SHA256]"))?,
                    );
                }
                1 => {
                    let event = DiskEvent::parse(line)
                        .ok_or_else(|| expected("disk REQUEST none|DISK_SHA256"))?;
                    if drive.is_none() {
                        return Err(format!(
                            "line {number}: a `disk` line needs a `disk-drive` line before it"
                        ));
                    }
                    disks.push(event);
                }
                2 => {
                    let port = line
                        .strip_prefix("mouse ")
                        .and_then(decimal::<u8>)
                        .filter(|port| (1..=4).contains(port))
                        .ok_or_else(|| expected("mouse 1|2|3|4"))?;
                    devices.mouse = Some(port);
                }
                3 => {
                    let sensor =
                        BioSensor::parse(line).ok_or_else(|| expected("bio-sensor PORT BPM"))?;
                    if devices
                        .bio_sensors
                        .last()
                        .is_some_and(|last| last.port >= sensor.port)
                    {
                        return Err(format!(
                            "line {number}: `bio-sensor` lines come in increasing port order"
                        ));
                    }
                    devices.bio_sensors.push(sensor);
                }
                4 => {
                    let port = line
                        .strip_prefix("voice-unit ")
                        .and_then(decimal::<u8>)
                        .filter(|port| (2..=4).contains(port))
                        .ok_or_else(|| expected("voice-unit 2|3|4"))?;
                    voice = Some(VoiceUnit {
                        port,
                        said: Vec::new(),
                    });
                }
                5 => {
                    let event =
                        SayEvent::parse(line).ok_or_else(|| expected("say REQUEST WORD|none"))?;
                    voice
                        .as_mut()
                        .ok_or_else(|| {
                            format!(
                                "line {number}: a `say` line needs a `voice-unit` line before it"
                            )
                        })?
                        .said
                        .push(event);
                }
                6 => {
                    paks.push(PakEvent::parse(line).ok_or_else(|| {
                        expected("pak REQUEST PORT none|rumble|controller SHA256")
                    })?)
                }
                7 => {
                    let code = line
                        .strip_prefix("cheat ")
                        .filter(|code| cheat_spelling(code))
                        .ok_or_else(|| {
                            expected("cheat XXXXXXXX YYYY")
                                + " in uppercase hexadecimal, separated by one space"
                        })?;
                    if cheat_lines.is_empty() {
                        first_cheat = number;
                    }
                    cheat_lines.push(code.to_owned());
                }
                8 => {
                    let request = line
                        .strip_prefix("gameshark ")
                        .and_then(decimal::<u32>)
                        .ok_or_else(|| expected("gameshark REQUEST"))?;
                    if presses.last().is_some_and(|&last| last >= request) {
                        return Err(format!(
                            "line {number}: `gameshark` lines name each request once, in increasing order"
                        ));
                    }
                    presses.push(request);
                }
                _ => {
                    let kind = line.strip_prefix("halt ").unwrap_or_default();
                    if kind.is_empty()
                        || !kind
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    {
                        return Err(format!(
                            "{} in lowercase letters, digits and underscores",
                            expected("halt KIND")
                        ));
                    }
                    halt = Some(kind.to_owned());
                }
            }
        }
        if !found_trace {
            return Err(format!("no `{TRACE}` line follows the controller script"));
        }
        // Count borrowed lines before allocating rows. Neither a declared
        // end nor repeated empty lines should determine the allocation.
        let rows = lines.clone().count();
        if checkpoint.is_some() && (voice.is_some() || !paks.is_empty() || !disks.is_empty()) {
            return Err("a checkpoint cannot resume a voice unit or Pak or disk changes".into());
        }
        let script = check_script(&script_text, first_script_line, start, rows)?;
        let mut trace = Vec::new();
        for (offset, line) in lines.enumerate() {
            let index = u64::from(start) + offset as u64;
            crate::check_trace_line(index, line)
                .map_err(|problem| format!("trace row {index}: {problem}"))?;
            trace.push(line.to_owned());
        }
        check_disks(drive.as_ref(), &disks, trace.len())?;
        check_devices(&devices, voice.as_ref(), &script, &paks)?;
        check_voice(voice.as_ref(), &script, &paks, trace.len())?;
        check_paks(&paks, trace.len())?;
        let cheats = check_cheats(&cheat_lines, first_cheat, &script)?;
        if let Some(&last) = presses.iter().find(|&&press| {
            press < start || u64::from(press) >= u64::from(start) + trace.len() as u64
        }) {
            return Err(format!(
                "`gameshark {last}` names a request the movie does not cover"
            ));
        }
        if !presses.is_empty() && cheats.is_none() {
            return Err("`gameshark` lines need `cheat` lines".to_owned());
        }
        Ok(Self {
            core,
            render,
            cartridge,
            timing: timing.unwrap_or_default(),
            checkpoint,
            script_text,
            script,
            drive,
            disks,
            devices,
            voice,
            paks,
            cheats,
            presses,
            halt,
            trace,
        })
    }

    fn header(&self) -> &'static str {
        if self.checkpoint.is_some() {
            return CHECKPOINT_HEADER;
        }
        if self.script.start().is_some_and(|start| {
            use crate::script::Pak;
            (0..4).any(|p| {
                matches!(
                    start.accessory(p),
                    Some(Pak::EmptyTransfer | Pak::TransferRestart { .. })
                )
            })
        }) {
            TRANSFER_HEADER
        } else {
            HEADER
        }
    }

    /// The movie as text, which [`Movie::parse`] reads back unchanged.
    pub fn to_text(&self) -> String {
        let mut text = head(
            self.header(),
            &self.core,
            self.render,
            self.cartridge,
            &self.timing,
            self.checkpoint.as_ref(),
        );
        text.push_str(&self.script_text);
        push_tail(
            &mut text,
            DriveParts {
                drive: self.drive.as_ref(),
                disks: &self.disks,
            },
            &self.devices,
            self.voice.as_ref(),
            &self.paks,
            CheatParts {
                cheats: self.cheats.as_ref(),
                presses: &self.presses,
            },
            self.halt.as_deref(),
            &self.trace,
        );
        text
    }

    /// The recording core's snapshot schema, as lowercase hexadecimal.
    pub fn core(&self) -> &str {
        &self.core
    }

    pub fn render(&self) -> Render {
        self.render
    }

    /// What the recording core resolved from the cartridge image.
    pub fn cartridge(&self) -> Cartridge {
        self.cartridge
    }

    /// The timing profile the recorded run asked for.
    pub fn timing(&self) -> &Timing {
        &self.timing
    }

    pub fn checkpoint(&self) -> Option<&Checkpoint> {
        self.checkpoint.as_ref()
    }

    /// Exclusive end in the original run's request numbers.
    pub fn end(&self) -> u32 {
        self.checkpoint.as_ref().map_or(0, |p| p.request) + self.requests()
    }

    /// The number of field requests the movie covers.
    pub fn requests(&self) -> u32 {
        u32::try_from(self.trace.len()).expect("checked against the script's end")
    }

    /// The kind of the halt during the last request, if the run halted.
    pub fn halt(&self) -> Option<&str> {
        self.halt.as_deref()
    }

    /// The 64DD attached at boot, if any.
    pub fn drive(&self) -> Option<&DiskDrive> {
        self.drive.as_ref()
    }

    /// The mouse and Bio Sensors fitted at boot.
    pub fn devices(&self) -> &Devices {
        &self.devices
    }

    /// The 64DD disk changes, in order.
    pub fn disks(&self) -> &[DiskEvent] {
        &self.disks
    }

    /// The Voice Recognition Unit and its utterances, if one was plugged in.
    pub fn voice(&self) -> Option<&VoiceUnit> {
        self.voice.as_ref()
    }

    /// The Pak changes, in order.
    pub fn paks(&self) -> &[PakEvent] {
        &self.paks
    }

    /// The cheat codes the run applied, if it had any.
    pub fn cheats(&self) -> Option<&Cheats> {
        self.cheats.as_ref()
    }

    /// The requests before which the GameShark button was held, in order.
    pub fn presses(&self) -> &[u32] {
        &self.presses
    }

    /// The parsed controller script, the Voice Recognition Unit, the Pak
    /// changes and the recorded trace row of each request, in order.
    pub fn into_parts(self) -> (Script, Option<VoiceUnit>, Vec<PakEvent>, Vec<String>) {
        (self.script, self.voice, self.paks, self.trace)
    }
}

/// The lines before the controller script.
fn head(
    header: &str,
    core: &str,
    render: Render,
    cartridge: Cartridge,
    timing: &Timing,
    checkpoint: Option<&Checkpoint>,
) -> String {
    let mut text = format!("{header}\ncore {core}\nrender {render}\n{cartridge}\n");
    if !timing.is_implied() {
        text.push_str(&format!("timing {timing}\n"));
    }
    if let Some(point) = checkpoint {
        text.push_str(&format!("checkpoint {} {}\n", point.request, point.sha256));
    }
    text
}

/// Write the lines that follow the controller script.
#[allow(clippy::too_many_arguments)]
fn push_tail(
    text: &mut String,
    drive: DriveParts<'_>,
    devices: &Devices,
    voice: Option<&VoiceUnit>,
    paks: &[PakEvent],
    cheats: CheatParts<'_>,
    halt: Option<&str>,
    trace: &[String],
) {
    if let Some(drive) = drive.drive {
        text.push_str(&format!("{drive}\n"));
    }
    for event in drive.disks {
        text.push_str(&format!("{event}\n"));
    }
    if let Some(port) = devices.mouse {
        text.push_str(&format!("mouse {port}\n"));
    }
    for sensor in &devices.bio_sensors {
        text.push_str(&format!("{sensor}\n"));
    }
    if let Some(voice) = voice {
        text.push_str(&format!("voice-unit {}\n", voice.port));
        for event in &voice.said {
            text.push_str(&format!("{event}\n"));
        }
    }
    for event in paks {
        text.push_str(&format!("{event}\n"));
    }
    for line in cheats.cheats.map(Cheats::lines).unwrap_or_default() {
        text.push_str(&format!("cheat {line}\n"));
    }
    for request in cheats.presses {
        text.push_str(&format!("gameshark {request}\n"));
    }
    if let Some(kind) = halt {
        text.push_str(&format!("halt {kind}\n"));
    }
    text.push_str(TRACE);
    text.push('\n');
    for row in trace {
        text.push_str(row);
        text.push('\n');
    }
}

/// Whether `code` is `XXXXXXXX YYYY` in uppercase hexadecimal, the one
/// spelling a movie uses.
fn cheat_spelling(code: &str) -> bool {
    let hex = |word: &str, digits: usize| {
        word.len() == digits
            && word
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    };
    code.split_once(' ')
        .is_some_and(|(first, second)| hex(first, 8) && hex(second, 4))
}

/// Check the cheat lines, the first at file line `first`, as a cheat file
/// for the RDRAM the start line installs. No lines means no cheats.
fn check_cheats(lines: &[String], first: usize, script: &Script) -> Result<Option<Cheats>, String> {
    if lines.is_empty() {
        return Ok(None);
    }
    let Some(Start::Boot { expansion_pak, .. }) = script.start() else {
        unreachable!("checked that the script declares `start boot`")
    };
    let rdram = if *expansion_pak { 8 << 20 } else { 4 << 20 };
    Cheats::parse(&lines.join("\n"), rdram)
        .map(Some)
        .map_err(|error| format!("the `cheat` lines (line 1 is file line {first}): {error}"))
}

/// Check the controller script, whose first line is file line `first`.
fn check_script(text: &str, first: usize, start: u32, rows: usize) -> Result<Script, String> {
    let script = Script::parse(text)
        .map_err(|error| format!("controller script (line 1 is file line {first}): {error}"))?;
    if script.program().is_none() {
        return Err("the controller script names no program".to_owned());
    }
    if !matches!(script.start(), Some(Start::Boot { .. })) {
        return Err("the controller script does not declare `start boot`".to_owned());
    }
    let end = script
        .end()
        .ok_or("the controller script has no `end` line")?;
    if end == 0 || end > u64::from(u32::MAX) {
        return Err(format!(
            "the controller script ends at {end}; a movie covers 1 to {} requests",
            u32::MAX
        ));
    }
    if script.has_input_before(u64::from(start)) {
        return Err("controller input precedes the checkpoint".into());
    }
    if end <= u64::from(start) || end - u64::from(start) != rows as u64 {
        return Err(format!(
            "the controller script ends at {end}, but {rows} trace rows follow"
        ));
    }
    Ok(script)
}

fn check_devices(
    devices: &Devices,
    voice: Option<&VoiceUnit>,
    script: &Script,
    paks: &[PakEvent],
) -> Result<(), String> {
    let held = devices
        .mouse
        .map(|port| (port, "the mouse"))
        .into_iter()
        .chain(
            devices
                .bio_sensors
                .iter()
                .map(|sensor| (sensor.port, "a Bio Sensor")),
        );
    let mut taken: Vec<(u8, &str)> = voice
        .map(|voice| (voice.port, "the Voice Recognition Unit"))
        .into_iter()
        .collect();
    for (port, device) in held {
        if let Some((_, other)) = taken.iter().find(|(other, _)| *other == port) {
            return Err(format!("port {port} holds both {other} and {device}"));
        }
        if let Some(Start::Boot { pak, ports, .. }) = script.start() {
            let boot = if port == 1 {
                pak.as_ref()
            } else {
                ports[usize::from(port) - 2].as_ref()
            };
            if boot.is_some() {
                return Err(format!(
                    "the start line puts a Pak in port {port}, which holds {device}"
                ));
            }
        }
        taken.push((port, device));
    }
    if let Some(port) = devices.mouse
        && let Some(event) = paks.iter().find(|event| event.port == port)
    {
        return Err(format!(
            "`{event}` names port {port}, which holds the mouse"
        ));
    }
    Ok(())
}

fn check_voice(
    voice: Option<&VoiceUnit>,
    script: &Script,
    paks: &[PakEvent],
    rows: usize,
) -> Result<(), String> {
    let Some(voice) = voice else {
        return Ok(());
    };
    if let Some(Start::Boot { ports, .. }) = script.start()
        && ports[usize::from(voice.port) - 2].is_some()
    {
        return Err(format!(
            "the start line puts a Pak in port {}, which holds the Voice Recognition Unit",
            voice.port
        ));
    }
    if let Some(event) = paks.iter().find(|event| event.port == voice.port) {
        return Err(format!(
            "`{event}` names port {}, which holds the Voice Recognition Unit",
            voice.port
        ));
    }
    if let Some(event) = voice
        .said
        .iter()
        .find(|event| event.request as usize >= rows)
    {
        return Err(format!(
            "`{event}` names a request at or after the end, {rows}"
        ));
    }
    if let Some(pair) = voice
        .said
        .windows(2)
        .find(|pair| pair[0].request >= pair[1].request)
    {
        return Err(format!(
            "`{}` does not follow `{}` in request order",
            pair[1], pair[0]
        ));
    }
    Ok(())
}

fn check_disks(drive: Option<&DiskDrive>, disks: &[DiskEvent], rows: usize) -> Result<(), String> {
    if let Some(event) = disks.iter().find(|event| event.request as usize >= rows) {
        return Err(format!(
            "`{event}` names a request at or after the end, {rows}"
        ));
    }
    if let Some(pair) = disks
        .windows(2)
        .find(|pair| pair[0].request > pair[1].request)
    {
        return Err(format!(
            "`{}` does not follow `{}` in request order",
            pair[1], pair[0]
        ));
    }
    let mut full = drive.is_some_and(|drive| drive.disk.is_some());
    for event in disks {
        if full == event.disk.is_some() {
            let drive = if full { "full" } else { "empty" };
            return Err(format!("`{event}` finds the drive {drive}"));
        }
        full = !full;
    }
    Ok(())
}

fn check_paks(paks: &[PakEvent], rows: usize) -> Result<(), String> {
    for event in paks {
        if event.request as usize >= rows {
            return Err(format!(
                "`{event}` names a request at or after the end, {rows}"
            ));
        }
    }
    for pair in paks.windows(2) {
        if (pair[0].request, pair[0].port) >= (pair[1].request, pair[1].port) {
            return Err(format!(
                "`{}` does not follow `{}` in request, then port, order",
                pair[1], pair[0]
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";
    const CART: Cartridge = Cartridge {
        save: Some((SaveDevice::Eeprom, 512)),
        television: Television::Ntsc,
        clock: false,
    };

    fn script(end: u32) -> String {
        format!(
            "program {DIGEST}\nstart boot expansion-pak save {DIGEST}\n0 0x1000 0 0\n1 port 2 0x8000 5 -7\nend {end}\n"
        )
    }

    fn rows(count: u32) -> Vec<String> {
        (0..count)
            .map(|index| format!("{index} {DIGEST} 320x240:{DIGEST} -"))
            .collect()
    }

    #[test]
    fn movie_preserves_manual_console_alongside_effective_board() {
        let input = script(2).replace("expansion-pak", "expansion-pak console eeprom4k ntsc");
        let movie = Movie::new(
            &[0; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &input,
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(text.contains(&input));
        let replay = Movie::parse(&text).unwrap();
        assert_eq!(replay.cartridge(), CART);
        assert_eq!(replay.to_text(), text);
    }

    #[test]
    fn only_extended_transfer_starts_require_the_marker() {
        for (pak, header) in [
            (format!("transfer {DIGEST} gbsave {DIGEST}"), HEADER),
            ("transfer none".into(), TRANSFER_HEADER),
            (
                format!("transfer {DIGEST} gbsave {DIGEST} gbclock 1"),
                TRANSFER_HEADER,
            ),
        ] {
            let movie = Movie::new(
                &[0; 32],
                Render::Off,
                CART,
                &Timing::default(),
                None,
                &script(2)
                    .replace("start boot expansion-pak", "start boot")
                    .replace(&format!("save {DIGEST}"), &pak),
                DriveParts::default(),
                &Devices::default(),
                None,
                &[],
                CheatParts::default(),
                None,
                &rows(2),
            )
            .unwrap();
            let text = movie.to_text();
            assert_eq!(text.lines().next(), Some(header));
            assert_eq!(Movie::parse(&text).unwrap().to_text(), text);
            let wrong = if header == HEADER {
                TRANSFER_HEADER
            } else {
                HEADER
            };
            assert!(Movie::parse(&text.replacen(header, wrong, 1)).is_err());
        }
    }

    #[test]
    fn a_movie_reads_back_what_it_writes() {
        let movie = Movie::new(
            &[0xab; 32],
            Render::Scale(1),
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(text.starts_with("pinch64-movie 2\ncore abab"), "{text}");
        assert!(
            text.contains(
                "\nrender 1\ncartridge save eeprom-512 television ntsc clock no\nprogram "
            ),
            "{text}"
        );
        assert!(text.contains("\nend 2\ntrace\n0 "), "{text}");
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.to_text(), text);
        assert_eq!(read.core(), "ab".repeat(32));
        assert_eq!(read.render(), Render::Scale(1));
        assert_eq!(read.cartridge(), CART);
        assert_eq!(read.requests(), 2);
        let (parsed, voice, paks, trace) = read.into_parts();
        assert_eq!(voice, None);
        assert!(paks.is_empty());
        assert_eq!(trace, rows(2));
        assert_eq!(parsed, Script::parse(&script(2)).unwrap());
        assert!(matches!(
            parsed.start(),
            Some(Start::Boot {
                expansion_pak: true,
                ..
            })
        ));
        // CRLF line ends read as the same movie.
        let crlf = Movie::parse(&text.replace('\n', "\r\n")).unwrap();
        assert_eq!(crlf.to_text(), text);
        // A script without a final newline still reads back.
        let off = Movie::new(
            &[0; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            script(2).trim_end(),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        assert!(off.to_text().contains("\nrender off\n"));
        assert!(off.to_text().contains("\nend 2\ntrace\n"));
    }

    #[test]
    fn a_checkpoint_binds_the_marker_and_absolute_request_range() {
        let good = format!(
            "{CHECKPOINT_HEADER}\ncore {DIGEST}\nrender off\n{CART}\ncheckpoint 1 {DIGEST}\n{}trace\n{}\n",
            script(2).replace("0 0x1000 0 0\n", ""),
            rows(2)[1]
        );
        let movie = Movie::parse(&good).unwrap();
        assert_eq!(movie.requests(), 1);
        assert_eq!(movie.end(), 2);
        assert_eq!(movie.to_text(), good);
        for bad in [
            good.replace(CHECKPOINT_HEADER, HEADER),
            good.replace(&format!("checkpoint 1 {DIGEST}\n"), ""),
            good.replace("checkpoint 1 ", "checkpoint 1 x"),
            good.replace("checkpoint 1 ", "checkpoint 2 "),
            good.replace("1 port", "0 port"),
            good.replace("trace\n1 ", "trace\n0 "),
            good.replace("trace\n", "voice-unit 4\ntrace\n"),
            good.replace("trace\n", "cheat 80000000 0000\ngameshark 0\ntrace\n"),
        ] {
            assert!(!Movie::parse(&bad).unwrap_err().is_empty(), "{bad}");
        }
    }

    #[test]
    fn invalid_trace_rows_are_bounded_before_copying() {
        let prefix = format!(
            "{HEADER}\ncore {DIGEST}\nrender off\n{CART}\n{}trace\n",
            script(2)
        );
        let empty = format!("{prefix}{}", "\n".repeat(4096));
        assert!(
            Movie::parse(&empty)
                .unwrap_err()
                .contains("4096 trace rows")
        );
        let long = format!("{prefix}{}\n{}\n", " ".repeat(4096), rows(2)[1]);
        assert!(
            Movie::parse(&long)
                .unwrap_err()
                .contains("trace row 0: exceeds 256 bytes")
        );
    }

    #[test]
    fn seeded_reader_movie_counts_match_the_recording_format() {
        let good = format!(
            "{HEADER}\ncore {DIGEST}\nrender off\n{CART}\n{}trace\n{}\n",
            script(2),
            rows(2).join("\n")
        );
        for sample in crate::reader_cases::samples() {
            let width = sample % 65536;
            let row = format!("{width}x65535:{DIGEST} 1:{DIGEST}");
            let text = good.replacen(&format!("320x240:{DIGEST} -"), &row, 1);
            assert_eq!(Movie::parse(&text).unwrap().to_text(), text);
            for bad in [
                text.replacen(&row, &format!("{}x65535:{DIGEST} -", width + 65536), 1),
                text.replacen(&row, &format!("- {sample}18446744073709551616:{DIGEST}"), 1),
                text.replacen("end 2", &format!("end {}", sample.max(3)), 1),
                text[..sample % (text.len() - 1)].to_owned(),
                text.repeat(2),
            ] {
                assert!(!Movie::parse(&bad).unwrap_err().is_empty());
            }
        }
    }

    #[test]
    fn incomplete_or_inconsistent_movies_are_refused() {
        let good = Movie::new(
            &[1; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap()
        .to_text();
        let row_1 = &rows(2)[1];
        for (bad, reason) in [
            (
                good.replacen("pinch64-movie 2", "pinch64-movie 3", 1),
                "first line",
            ),
            (
                good.replacen("pinch64-movie 2", "pinch64-movie 1", 1),
                "version 1 movie",
            ),
            (good.replacen("core 0101", "core 0x01", 1), "line 2"),
            (good.replacen("core ", "kore ", 1), "line 2"),
            (good.replacen("render off", "render 3", 1), "line 3"),
            (good.replacen("trace\n", "", 1), "no `trace`"),
            (
                good.replacen(&format!("{row_1}\n"), "", 1),
                "but 1 trace rows",
            ),
            (format!("{good}2 {DIGEST} - -\n"), "but 3 trace rows"),
            (good.replacen("end 2\n", "", 1), "no `end`"),
            (
                good.replacen(&format!("program {DIGEST}\n"), "", 1),
                "no program",
            ),
            (
                good.replacen("start boot", "start fresh #", 1),
                "start boot",
            ),
            (good.replacen(" 320x240:", " 320x240-", 1), "trace row 0"),
            (good.replacen("320x240:", "65536x240:", 1), "trace row 0"),
            (good.replacen("320x240:", "320x0240:", 1), "trace row 0"),
            (
                good.replacen(" -\n", &format!(" 0:{DIGEST}\n"), 1),
                "trace row 0",
            ),
            (
                good.replacen(row_1, &row_1.replacen('1', "2", 1), 1),
                "trace row 1",
            ),
            (
                good.replacen("0 0x1000 0 0", "0 0x1000 0", 1),
                "file line 5): line 3",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
        let empty = format!(
            "{HEADER}\ncore {DIGEST}\nrender off\n{CART}\nprogram {DIGEST}\nstart boot\nend 0\ntrace\n"
        );
        assert!(Movie::parse(&empty).unwrap_err().contains("1 to"));
        assert!(
            Movie::new(
                &[0; 32],
                Render::Off,
                CART,
                &Timing::default(),
                None,
                &script(3),
                DriveParts::default(),
                &Devices::default(),
                None,
                &[],
                CheatParts::default(),
                None,
                &rows(2)
            )
            .is_err()
        );
        assert!(
            Movie::new(
                &[0; 32],
                Render::Scale(3),
                CART,
                &Timing::default(),
                None,
                &script(2),
                DriveParts::default(),
                &Devices::default(),
                None,
                &[],
                CheatParts::default(),
                None,
                &rows(2)
            )
            .is_err()
        );
    }

    #[test]
    fn pak_lines_follow_the_script_in_order() {
        let paks = [
            PakEvent {
                request: 0,
                port: 2,
                slot: PakSlot::Empty,
            },
            PakEvent {
                request: 1,
                port: 1,
                slot: PakSlot::Controller(DIGEST.to_owned()),
            },
            PakEvent {
                request: 1,
                port: 4,
                slot: PakSlot::Rumble,
            },
        ];
        let movie = Movie::new(
            &[2; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &paks,
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains(&format!(
                "\nend 2\npak 0 2 none\npak 1 1 controller {DIGEST}\npak 1 4 rumble\ntrace\n"
            )),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.paks(), paks);
        assert_eq!(read.to_text(), text);
        for (bad, reason) in [
            (
                text.replace("pak 0 2 none", "pak 2 2 none"),
                "at or after the end",
            ),
            (text.replace("pak 1 4 rumble", "pak 0 1 rumble"), "order"),
            (text.replace("pak 1 4 rumble", "pak 1 1 rumble"), "order"),
            (text.replace("pak 1 4 rumble", "pak 1 5 rumble"), "line 12"),
            (
                text.replace("pak 1 4 rumble", "pak 1 4 rumble x"),
                "line 12",
            ),
            (
                text.replace("pak 1 4 rumble", "pak 1 4 controller"),
                "line 12",
            ),
            (text.replace("pak 1 4 rumble", "pak -1 4 rumble"), "line 12"),
            (
                text.replace("pak 1 4 rumble\n", "pak 1 4 rumble\n0 0x0000 0 0\n"),
                "line 13",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
    }

    #[test]
    fn disk_lines_come_first_after_the_script() {
        const OTHER: &str = "18b7c3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";
        let drive = DiskDrive {
            ipl: OTHER.to_owned(),
            disk: Some(DIGEST.to_owned()),
        };
        let disks = [
            DiskEvent {
                request: 0,
                disk: None,
            },
            DiskEvent {
                request: 0,
                disk: Some(OTHER.to_owned()),
            },
            DiskEvent {
                request: 1,
                disk: None,
            },
        ];
        let paks = [PakEvent {
            request: 1,
            port: 1,
            slot: PakSlot::Rumble,
        }];
        let movie = Movie::new(
            &[2; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts {
                drive: Some(&drive),
                disks: &disks,
            },
            &Devices::default(),
            None,
            &paks,
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains(&format!(
                "\nend 2\ndisk-drive {OTHER} disk {DIGEST}\ndisk 0 none\ndisk 0 {OTHER}\ndisk 1 none\npak 1 1 rumble\ntrace\n"
            )),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.drive(), Some(&drive));
        assert_eq!(read.disks(), disks);
        assert_eq!(read.to_text(), text);

        let alone = text
            .replace(&format!(" disk {DIGEST}\n"), "\n")
            .replace("disk 0 none\n", "");
        assert_eq!(Movie::parse(&alone).unwrap().drive().unwrap().disk, None);

        let first = format!("disk-drive {OTHER} disk {DIGEST}\n");
        for (bad, reason) in [
            (
                text.replace("disk 1 none", "disk 2 none"),
                "at or after the end",
            ),
            (
                text.replace(&format!("disk 0 {OTHER}"), &format!("disk 1 {OTHER}"))
                    .replace("disk 1 none", "disk 0 none"),
                "order",
            ),
            (text.replace(&first, ""), "needs a `disk-drive` line"),
            (
                text.replace(&first, &format!("{first}{first}")),
                "at most one",
            ),
            (
                text.replace("disk 1 none\npak 1 1 rumble", "pak 1 1 rumble\ndisk 1 none"),
                "in the order",
            ),
            (text.replace("disk 1 none", "disk 1 nothing"), "line 13"),
            (
                text.replace(&format!(" disk {DIGEST}\n"), "\n"),
                "`disk 0 none` finds the drive empty",
            ),
            (text.replace("disk 0 none\n", ""), "finds the drive full"),
            (text.replace("disk 1 none", "disk -1 none"), "line 13"),
            (
                text.replace(&first, &format!("disk-drive {OTHER} {DIGEST}\n")),
                "line 10",
            ),
            (
                text.replace(&first, &format!("disk-drive {OTHER} disk {DIGEST} x\n")),
                "line 10",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
    }

    #[test]
    fn mouse_and_bio_sensor_lines_follow_the_disk_lines() {
        let devices = Devices {
            mouse: Some(2),
            bio_sensors: vec![
                BioSensor {
                    port: 1,
                    beats_per_minute: 75,
                },
                BioSensor {
                    port: 3,
                    beats_per_minute: 0,
                },
            ],
        };
        let paks = [PakEvent {
            request: 1,
            port: 4,
            slot: PakSlot::Rumble,
        }];
        let movie = Movie::new(
            &[2; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &devices,
            None,
            &paks,
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains(
                "\nend 2\nmouse 2\nbio-sensor 1 75\nbio-sensor 3 0\npak 1 4 rumble\ntrace\n"
            ),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.devices(), &devices);
        assert_eq!(read.to_text(), text);
        for (bad, reason) in [
            (
                text.replace("mouse 2\n", "mouse 5\n"),
                "expected `mouse 1|2|3|4`",
            ),
            (
                text.replace("mouse 2\n", "mouse 2\nmouse 4\n"),
                "at most one",
            ),
            (
                text.replace("mouse 2\n", "")
                    .replace("bio-sensor 3 0\n", "bio-sensor 3 0\nmouse 2\n"),
                "in the order",
            ),
            (
                text.replace("bio-sensor 3 0\n", "bio-sensor 1 60\n"),
                "increasing port order",
            ),
            (
                text.replace("bio-sensor 3 0", "bio-sensor 3 x"),
                "bio-sensor PORT BPM",
            ),
            (
                text.replace("bio-sensor 3 0", "bio-sensor 0 60"),
                "bio-sensor PORT BPM",
            ),
            (
                text.replace("bio-sensor 3 0", "bio-sensor 2 60"),
                "port 2 holds both the mouse and a Bio Sensor",
            ),
            (
                text.replace("pak 1 4 rumble", "pak 1 2 rumble"),
                "names port 2, which holds the mouse",
            ),
            (
                text.replace(
                    &format!("save {DIGEST}\n"),
                    &format!("save {DIGEST} rumble\n"),
                ),
                "the start line puts a Pak in port 1, which holds a Bio Sensor",
            ),
            (
                text.replace("pak 1 4 rumble\n", "voice-unit 3\npak 1 4 rumble\n"),
                "port 3 holds both the Voice Recognition Unit and a Bio Sensor",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
    }

    #[test]
    fn voice_lines_come_between_the_script_and_the_pak_lines() {
        let voice = VoiceUnit {
            port: 4,
            said: vec![
                SayEvent {
                    request: 0,
                    utterance: Utterance::Word(12),
                },
                SayEvent {
                    request: 2,
                    utterance: Utterance::Unmatched,
                },
            ],
        };
        let paks = [PakEvent {
            request: 1,
            port: 1,
            slot: PakSlot::Rumble,
        }];
        let movie = Movie::new(
            &[4; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(3),
            DriveParts::default(),
            &Devices::default(),
            Some(&voice),
            &paks,
            CheatParts::default(),
            Some("unsupported_address"),
            &rows(3),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains(
                "\nend 3\nvoice-unit 4\nsay 0 12\nsay 2 none\npak 1 1 rumble\nhalt unsupported_address\ntrace\n"
            ),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.voice(), Some(&voice));
        assert_eq!(read.to_text(), text);
        // A unit with nothing said is a line of its own.
        let quiet = VoiceUnit {
            port: 2,
            said: Vec::new(),
        };
        let quiet = Movie::new(
            &[4; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(3),
            DriveParts::default(),
            &Devices::default(),
            Some(&quiet),
            &[],
            CheatParts::default(),
            None,
            &rows(3),
        )
        .unwrap();
        assert!(quiet.to_text().contains("\nend 3\nvoice-unit 2\ntrace\n"));
        assert!(quiet.voice().unwrap().said.is_empty());
        // Line 10 is `voice-unit 4`, 11 and 12 the `say` lines.
        for (bad, reason) in [
            (
                text.replace("voice-unit 4", "voice-unit 1"),
                "line 10: expected `voice-unit",
            ),
            (
                text.replace("voice-unit 4", "voice-unit 5"),
                "line 10: expected `voice-unit",
            ),
            (
                text.replace("voice-unit 4", "voice-unit 04"),
                "line 10: expected `voice-unit",
            ),
            (
                text.replace("voice-unit 4", "voice-unit 4 x"),
                "line 10: expected `voice-unit",
            ),
            (
                text.replace("voice-unit 4\n", ""),
                "line 10: a `say` line needs a `voice-unit`",
            ),
            (
                text.replace("say 0 12\n", "say 0 12\nvoice-unit 3\n"),
                "line 12: `voice-unit` lines come",
            ),
            (
                text.replace("voice-unit 4\n", "voice-unit 4\nvoice-unit 3\n"),
                "line 11: `voice-unit` lines come",
            ),
            (
                text.replacen(
                    &format!("save {DIGEST}\n"),
                    &format!("save {DIGEST} port 4 rumble\n"),
                    1,
                ),
                "the start line puts a Pak in port 4",
            ),
            (
                text.replace("say 0 12", "say 0 012"),
                "line 11: expected `say",
            ),
            (
                text.replace("say 0 12", "say 0 65536"),
                "line 11: expected `say",
            ),
            (
                text.replace("say 0 12", "say -1 12"),
                "line 11: expected `say",
            ),
            (text.replace("say 0 12", "say 0"), "line 11: expected `say"),
            (
                text.replace("say 0 12", "say 0 12 1"),
                "line 11: expected `say",
            ),
            (text.replace("say 2 none", "say 0 none"), "in request order"),
            (
                text.replace("say 2 none", "say 3 none"),
                "at or after the end",
            ),
            (
                text.replace("pak 1 1 rumble", "pak 1 4 rumble"),
                "holds the Voice Recognition Unit",
            ),
            (
                text.replace("say 2 none\npak 1 1 rumble", "pak 1 1 rumble\nsay 2 none"),
                "line 13: `say` lines come",
            ),
            (
                text.replace("voice-unit 4\n", "voice-unit 4\n0 0x0000 0 0\n"),
                "line 11: expected a `disk-drive`",
            ),
            (
                text.replace("\nend 3\n", "\nvoice-unit 4\nend 3\n"),
                "line 10: expected a `disk-drive`",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
    }

    /// Without a `timing` line a movie is of the first exact profile, so the
    /// files written before the line existed keep their bytes and meaning.
    #[test]
    fn a_timing_line_names_any_profile_but_the_first_exact_one() {
        let movie = |timing: &Timing| {
            Movie::new(
                &[1; 32],
                Render::Off,
                CART,
                timing,
                None,
                &script(2),
                DriveParts::default(),
                &Devices::default(),
                None,
                &[],
                CheatParts::default(),
                None,
                &rows(2),
            )
            .unwrap()
        };
        let exact = Timing::of(&pinch64_core::Engine::Exact.timing_profile());
        let plain = movie(&exact).to_text();
        assert_eq!(exact, Timing::default());
        assert_eq!(plain.lines().nth(4), script(2).lines().next());
        assert_eq!(*Movie::parse(&plain).unwrap().timing(), exact);

        let fast = Timing::of(&pinch64_core::Engine::Fast.timing_profile());
        let text = movie(&fast).to_text();
        let line = format!("timing fast {}", fast.version);
        assert_eq!(
            text,
            plain.replacen("program ", &format!("{line}\nprogram "), 1)
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(*read.timing(), fast);
        assert_eq!(read.to_text(), text);

        // Another version or an unknown name is readable, for the replay to
        // name when it refuses the movie.
        for other in ["timing fast 250", "timing exact 2", "timing later 1"] {
            let text = text.replacen(&line, other, 1);
            let read = Movie::parse(&text).unwrap();
            assert_eq!(format!("timing {}", read.timing()), other);
            assert_eq!(read.to_text(), text);
        }
        for bad in [
            "timing exact 1",
            "timing fast 0",
            "timing fast 01",
            "timing fast 256",
            "timing fast",
            "timing  1",
            "timing Fast 1",
            "timing fast 1 ",
        ] {
            let error = Movie::parse(&text.replacen(&line, bad, 1)).unwrap_err();
            assert!(error.starts_with("line 5 is not `timing"), "{error}");
        }
        // The line has one place, and later lines keep their numbers.
        let twice = text.replacen(&line, &format!("{line}\n{line}"), 1);
        assert!(Movie::parse(&twice).is_err());
        let late = plain.replacen("trace\n", &format!("{line}\ntrace\n"), 1);
        assert!(Movie::parse(&late).is_err());
        let number = 1 + text.lines().position(|line| line == "trace").unwrap();
        let bad_pak = text.replacen("trace\n", "pak 0 9 none\ntrace\n", 1);
        let error = Movie::parse(&bad_pak).unwrap_err();
        assert!(error.starts_with(&format!("line {number}:")), "{error}");
        let bad_script = text.replacen("start boot", "bogus\nstart boot", 1);
        let error = Movie::parse(&bad_script).unwrap_err();
        assert!(error.contains("file line 6): line 2"), "{error}");
    }

    #[test]
    fn the_cartridge_line_has_one_spelling_per_board() {
        use pinch64_core::FlashModel;
        for (cartridge, line) in [
            (
                Cartridge {
                    save: None,
                    television: Television::Mpal,
                    clock: false,
                },
                "cartridge save none television mpal clock no",
            ),
            (
                Cartridge {
                    save: None,
                    television: Television::Pal,
                    clock: false,
                },
                "cartridge save none television pal clock no",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::Sram, 98304)),
                    television: Television::Ntsc,
                    clock: true,
                },
                "cartridge save sram-98304 television ntsc clock yes",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::FlashRam(FlashModel::Matsushita), 131072)),
                    television: Television::Ntsc,
                    clock: false,
                },
                "cartridge save flashram-matsushita-131072 television ntsc clock no",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::FlashRam(FlashModel::Mx29l1100), 131072)),
                    television: Television::Pal,
                    clock: false,
                },
                "cartridge save flashram-mx29l1100-131072 television pal clock no",
            ),
        ] {
            assert_eq!(cartridge.to_string(), line);
            assert_eq!(Cartridge::parse(line), Some(cartridge));
        }
        let good = Movie::new(
            &[1; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap()
        .to_text();
        for bad in [
            "cartridge save eeprom-0512 television ntsc clock no",
            "cartridge save eeprom-0 television ntsc clock no",
            "cartridge save eeprom television ntsc clock no",
            "cartridge save flashram-131072 television ntsc clock no",
            "cartridge save none television pal-m clock no",
            "cartridge save none television ntsc clock maybe",
            "cartridge save none television ntsc",
            "cartridge save none  television ntsc clock no",
        ] {
            let text = good.replacen(&CART.to_string(), bad, 1);
            let error = Movie::parse(&text).unwrap_err();
            assert!(
                error.starts_with("line 4 is not `cartridge"),
                "{error} for {bad}"
            );
        }
    }

    #[test]
    fn a_halt_line_comes_last_before_the_trace() {
        let paks = [PakEvent {
            request: 0,
            port: 1,
            slot: PakSlot::Rumble,
        }];
        let movie = Movie::new(
            &[3; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &paks,
            CheatParts::default(),
            Some("stalled_address_error_delivered"),
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains("\nend 2\npak 0 1 rumble\nhalt stalled_address_error_delivered\ntrace\n"),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.halt(), Some("stalled_address_error_delivered"));
        assert_eq!(read.to_text(), text);
        let plain = Movie::new(
            &[3; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        assert_eq!(plain.halt(), None);
        for (bad, reason) in [
            (
                text.replace("halt stalled", "halt Stalled"),
                "line 11: expected `halt KIND`",
            ),
            (
                text.replace("halt stalled_address_error_delivered", "halt "),
                "line 11: expected `halt KIND`",
            ),
            (
                text.replace("halt stalled_address_error_delivered", "halt a b"),
                "line 11: expected `halt KIND`",
            ),
            (
                text.replace("\ntrace\n", "\nhalt unsupported_address\ntrace\n"),
                "line 12: only `trace` follows `halt`",
            ),
            (
                text.replace("\ntrace\n", "\npak 1 2 none\ntrace\n"),
                "line 12: only `trace` follows `halt`",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error} for:\n{bad}");
        }
    }

    #[test]
    fn gameshark_lines_name_the_requests_that_hold_the_button() {
        let cheats = Cheats::parse("8933B220 0102", 8 << 20).unwrap();
        let movie = Movie::new(
            &[4; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(3),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts {
                cheats: Some(&cheats),
                presses: &[0, 2],
            },
            None,
            &rows(3),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains("\nend 3\ncheat 8933B220 0102\ngameshark 0\ngameshark 2\ntrace\n"),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.to_text(), text);
        assert_eq!(read.presses(), [0, 2]);
        for (bad, reason) in [
            (
                text.replace("gameshark 0\ngameshark 2", "gameshark 2\ngameshark 0"),
                "`gameshark` lines name each request once, in increasing order",
            ),
            (
                text.replace("gameshark 0\n", "gameshark 2\n"),
                "`gameshark` lines name each request once, in increasing order",
            ),
            (
                text.replace("gameshark 2", "gameshark 3"),
                "`gameshark 3` names a request the movie does not cover",
            ),
            (
                text.replace("gameshark 2", "gameshark +2"),
                "expected `gameshark REQUEST`",
            ),
            (
                text.replace("cheat 8933B220 0102\n", ""),
                "`gameshark` lines need `cheat` lines",
            ),
            (
                text.replace(
                    "gameshark 0\ngameshark 2\n",
                    "gameshark 0\ncheat 8933B220 0102\n",
                ),
                "lines come after the controller script in the order",
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn cheat_lines_come_after_the_pak_lines_and_bind_their_codes() {
        let cheats = Cheats::parse(
            "# lives\n8033b21e 0063\n\nD033AFA1  0020\n8133B220 0102",
            8 << 20,
        )
        .unwrap();
        assert_eq!(
            cheats.lines(),
            ["8033B21E 0063", "D033AFA1 0020", "8133B220 0102"]
        );
        let paks = [PakEvent {
            request: 1,
            port: 1,
            slot: PakSlot::Rumble,
        }];
        let movie = Movie::new(
            &[4; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &paks,
            CheatParts {
                cheats: Some(&cheats),
                presses: &[],
            },
            Some("unsupported_address"),
            &rows(2),
        )
        .unwrap();
        let text = movie.to_text();
        assert!(
            text.contains(
                "\nend 2\npak 1 1 rumble\ncheat 8033B21E 0063\ncheat D033AFA1 0020\ncheat 8133B220 0102\nhalt unsupported_address\ntrace\n"
            ),
            "{text}"
        );
        let read = Movie::parse(&text).unwrap();
        assert_eq!(read.to_text(), text);
        assert_eq!(read.cheats().unwrap().lines(), cheats.lines());
        assert_eq!(read.cheats().unwrap().len(), cheats.len());
        // Without cheats the movie has no cheat lines.
        let plain = Movie::new(
            &[4; 32],
            Render::Off,
            CART,
            &Timing::default(),
            None,
            &script(2),
            DriveParts::default(),
            &Devices::default(),
            None,
            &[],
            CheatParts::default(),
            None,
            &rows(2),
        )
        .unwrap();
        assert!(plain.cheats().is_none());
        assert!(!plain.to_text().contains("cheat"));
        // The start line decides the RDRAM that codes must fit.
        let high = text.replace("cheat 8133B220 0102", "cheat 80500000 0001");
        assert!(Movie::parse(&high).is_ok());
        let small = high.replace("start boot expansion-pak ", "start boot ");
        let spelling = " in uppercase hexadecimal, separated by one space";
        for (bad, reason) in [
            (
                small,
                "the `cheat` lines (line 1 is file line 11): line 3: address 500000 is outside the 4 MiB of installed RDRAM".to_owned(),
            ),
            (
                text.replace("cheat 8033B21E", "cheat 8033b21e"),
                format!("line 11: expected `cheat XXXXXXXX YYYY`{spelling}"),
            ),
            (
                text.replace("cheat 8033B21E 0063", "cheat 8033B21E  0063"),
                format!("line 11: expected `cheat XXXXXXXX YYYY`{spelling}"),
            ),
            (
                text.replace("cheat 8033B21E 0063", "cheat 8033B21E 0063 # lives"),
                format!("line 11: expected `cheat XXXXXXXX YYYY`{spelling}"),
            ),
            (
                text.replace("cheat 8033B21E 0063", "cheat 8033B21E"),
                format!("line 11: expected `cheat XXXXXXXX YYYY`{spelling}"),
            ),
            (
                text.replace("cheat 8033B21E 0063", "cheat 7033B21E 0063"),
                "the `cheat` lines (line 1 is file line 11): line 1:".to_owned(),
            ),
            (
                text.replace("cheat 8133B220 0102\n", "cheat 8133B220 0102\npak 1 2 none\n"),
                "line 14: `pak` lines come after the controller script in the order".to_owned(),
            ),
            (
                text.replace("pak 1 1 rumble\ncheat 8033B21E 0063", "cheat 8033B21E 0063\npak 1 1 rumble"),
                "line 11: `pak` lines come after".to_owned(),
            ),
        ] {
            let error = Movie::parse(&bad).unwrap_err();
            assert!(error.contains(&reason), "{error}, wanted {reason}, for:\n{bad}");
        }
    }
}
