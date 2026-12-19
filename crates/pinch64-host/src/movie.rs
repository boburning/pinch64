// SPDX-License-Identifier: GPL-3.0-or-later

//! Movies: one text file that holds a cartridge run's controller input and
//! what the run produced, so that the run can be shared and verified.
//!
//! ```text
//! pinch64-movie 2
//! core SHA256
//! render off|1|2
//! cartridge save KIND television ntsc|pal clock no|yes
//! program SHA256
//! start boot ...
//! ...controller changes...
//! end N
//! pak REQUEST PORT none|rumble|controller SHA256
//! ...
//! halt KIND
//! trace
//! 0 DIGEST VIDEO AUDIO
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
//! - The lines from `program` to `end` are a [controller script](crate::script)
//!   in the recording format. It must name the program, declare a cartridge
//!   `start boot` and end at the run's request count `N`, which is at
//!   least 1. The start line binds the memory choices, the save, the
//!   cartridge clock and the controller accessories at boot by content.
//! - Each optional `pak` line is a Pak change that took effect before
//!   request `REQUEST` (below `N`) on controller `PORT` (1 to 4): a removal,
//!   a Rumble Pak insertion or the insertion of a Controller Pak with
//!   contents of that SHA-256. Lines are ordered by request, then port, with
//!   at most one per port and request.
//! - An optional `halt` line says that the run halted during its last
//!   request, `N - 1`, and names the halt's kind in lowercase letters,
//!   digits and underscores. That request's row is still in the trace.
//! - `trace` is followed by exactly `N` rows in the
//!   [trace format](crate::trace_line), for requests `0` to `N - 1`.
//!
//! The file holds no image, save or accessory bytes. A replay supplies
//! them, and the start line refuses others.

use crate::script::{Script, Start};
use pinch64_core::{BootTelevision, CartridgeImage, FlashModel, SaveDevice};

/// The first line of a version 2 movie.
pub const HEADER: &str = "pinch64-movie 2";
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
    /// Whether the boot code reports a PAL television.
    pub pal: bool,
    /// Whether a Joybus real-time clock is fitted.
    pub clock: bool,
}

impl Cartridge {
    /// What the running core resolves for `image`.
    pub fn of(image: &CartridgeImage) -> Self {
        Self {
            save: image.save_board().map(|board| (board.device, board.bytes)),
            // Name every television so that a new one needs its own spelling.
            pal: match image.boot_television() {
                BootTelevision::PalDestination => true,
                BootTelevision::NtscDefault | BootTelevision::NtscRegionFree => false,
            },
            clock: image.has_joybus_clock(),
        }
    }

    /// Parse a `cartridge` line, which must be in the form [`Display`]
    /// writes, so that one value has one spelling.
    ///
    /// [`Display`]: std::fmt::Display
    fn parse(line: &str) -> Option<Self> {
        let words: Vec<&str> = line.split(' ').collect();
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
        let save = match save.split('-').collect::<Vec<_>>()[..] {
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
        let pal = match television {
            "ntsc" => false,
            "pal" => true,
            _ => return None,
        };
        let clock = match clock {
            "no" => false,
            "yes" => true,
            _ => return None,
        };
        let cartridge = Self { save, pal, clock };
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
        let television = if self.pal { "pal" } else { "ntsc" };
        let clock = if self.clock { "yes" } else { "no" };
        write!(f, " television {television} clock {clock}")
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

/// A parsed movie. The script and every row have been checked.
#[derive(Debug)]
pub struct Movie {
    core: String,
    render: Render,
    cartridge: Cartridge,
    script_text: String,
    script: Script,
    paks: Vec<PakEvent>,
    halt: Option<String>,
    trace: Vec<String>,
}

impl Movie {
    /// Assemble a movie from a recorded script and its trace rows. The
    /// result is checked by [`Movie::parse`], so it always reads back.
    pub fn new(
        core: &[u8; 32],
        render: Render,
        cartridge: Cartridge,
        script_text: &str,
        paks: &[PakEvent],
        halt: Option<&str>,
        trace: &[String],
    ) -> Result<Self, String> {
        let core: String = core.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut text =
            format!("{HEADER}\ncore {core}\nrender {render}\n{cartridge}\n{script_text}");
        if !text.ends_with('\n') {
            text.push('\n');
        }
        for event in paks {
            text.push_str(&format!("{event}\n"));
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
        Self::parse(&text)
    }

    /// Parse a movie, or say which line is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        let first = lines.next();
        if first == Some(VERSION_1) {
            return Err(format!(
                "this is a version 1 movie, which does not record the cartridge's save board, television or clock; record the run again to make a `{HEADER}` file"
            ));
        }
        if first != Some(HEADER) {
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
            "line 4 is not `cartridge save none|eeprom-BYTES|sram-BYTES|flashram-MODEL-BYTES television ntsc|pal clock no|yes`",
        )?;
        let mut script_text = String::new();
        let mut paks = Vec::new();
        let mut halt = None;
        let mut found_trace = false;
        // Pak lines follow the script, from the first one to `trace` or a
        // `halt` line, which only `trace` follows.
        for (index, line) in lines.by_ref().enumerate() {
            if line == TRACE {
                found_trace = true;
                break;
            }
            if halt.is_some() {
                return Err(format!("line {}: only `{TRACE}` follows `halt`", index + 5));
            }
            if let Some(kind) = line.strip_prefix("halt ") {
                if kind.is_empty()
                    || !kind
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                {
                    return Err(format!(
                        "line {}: expected `halt KIND` in lowercase letters, digits and underscores",
                        index + 5
                    ));
                }
                halt = Some(kind.to_owned());
                continue;
            }
            if line.starts_with("pak ") || !paks.is_empty() {
                let event = PakEvent::parse(line).ok_or_else(|| {
                    format!(
                        "line {}: expected `pak REQUEST PORT none|rumble|controller SHA256`",
                        index + 5
                    )
                })?;
                paks.push(event);
                continue;
            }
            script_text.push_str(line);
            script_text.push('\n');
        }
        if !found_trace {
            return Err(format!("no `{TRACE}` line follows the controller script"));
        }
        let trace: Vec<String> = lines.map(str::to_owned).collect();
        let script = check_script(&script_text, trace.len())?;
        check_paks(&paks, trace.len())?;
        check_rows(&trace)?;
        Ok(Self {
            core,
            render,
            cartridge,
            script_text,
            script,
            paks,
            halt,
            trace,
        })
    }

    /// The movie as text, which [`Movie::parse`] reads back unchanged.
    pub fn to_text(&self) -> String {
        let mut text = format!(
            "{HEADER}\ncore {}\nrender {}\n{}\n{}",
            self.core, self.render, self.cartridge, self.script_text
        );
        for event in &self.paks {
            text.push_str(&format!("{event}\n"));
        }
        if let Some(kind) = &self.halt {
            text.push_str(&format!("halt {kind}\n"));
        }
        text.push_str(TRACE);
        text.push('\n');
        for row in &self.trace {
            text.push_str(row);
            text.push('\n');
        }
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

    /// The number of field requests the movie covers.
    pub fn requests(&self) -> u32 {
        u32::try_from(self.trace.len()).expect("checked against the script's end")
    }

    /// The kind of the halt during the last request, if the run halted.
    pub fn halt(&self) -> Option<&str> {
        self.halt.as_deref()
    }

    /// The Pak changes, in order.
    pub fn paks(&self) -> &[PakEvent] {
        &self.paks
    }

    /// The parsed controller script, the Pak changes and the recorded trace
    /// row of each request, in order.
    pub fn into_parts(self) -> (Script, Vec<PakEvent>, Vec<String>) {
        (self.script, self.paks, self.trace)
    }
}

fn check_script(text: &str, rows: usize) -> Result<Script, String> {
    // Script lines count from the first line after `cartridge`, file line 5.
    let script = Script::parse(text)
        .map_err(|error| format!("controller script (line 1 is file line 5): {error}"))?;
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
    if end != rows as u64 {
        return Err(format!(
            "the controller script ends at {end}, but {rows} trace rows follow"
        ));
    }
    Ok(script)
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

fn check_rows(trace: &[String]) -> Result<(), String> {
    for (index, row) in trace.iter().enumerate() {
        crate::check_trace_line(index as u64, row)
            .map_err(|problem| format!("trace row {index}: {problem}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "87dbc3d1060a5c16d8dfaf64ff2043d93ecdc05b828d05b96052b4cf96daad99";
    const CART: Cartridge = Cartridge {
        save: Some((SaveDevice::Eeprom, 512)),
        pal: false,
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
    fn a_movie_reads_back_what_it_writes() {
        let movie = Movie::new(
            &[0xab; 32],
            Render::Scale(1),
            CART,
            &script(2),
            &[],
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
        let (parsed, paks, trace) = read.into_parts();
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
            script(2).trim_end(),
            &[],
            None,
            &rows(2),
        )
        .unwrap();
        assert!(off.to_text().contains("\nrender off\n"));
        assert!(off.to_text().contains("\nend 2\ntrace\n"));
    }

    #[test]
    fn incomplete_or_inconsistent_movies_are_refused() {
        let good = Movie::new(&[1; 32], Render::Off, CART, &script(2), &[], None, &rows(2))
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
        assert!(Movie::new(&[0; 32], Render::Off, CART, &script(3), &[], None, &rows(2)).is_err());
        assert!(
            Movie::new(
                &[0; 32],
                Render::Scale(3),
                CART,
                &script(2),
                &[],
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
            &script(2),
            &paks,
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
    fn the_cartridge_line_has_one_spelling_per_board() {
        use pinch64_core::FlashModel;
        for (cartridge, line) in [
            (
                Cartridge {
                    save: None,
                    pal: true,
                    clock: false,
                },
                "cartridge save none television pal clock no",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::Sram, 98304)),
                    pal: false,
                    clock: true,
                },
                "cartridge save sram-98304 television ntsc clock yes",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::FlashRam(FlashModel::Matsushita), 131072)),
                    pal: false,
                    clock: false,
                },
                "cartridge save flashram-matsushita-131072 television ntsc clock no",
            ),
            (
                Cartridge {
                    save: Some((SaveDevice::FlashRam(FlashModel::Mx29l1100), 131072)),
                    pal: true,
                    clock: false,
                },
                "cartridge save flashram-mx29l1100-131072 television pal clock no",
            ),
        ] {
            assert_eq!(cartridge.to_string(), line);
            assert_eq!(Cartridge::parse(line), Some(cartridge));
        }
        let good = Movie::new(&[1; 32], Render::Off, CART, &script(2), &[], None, &rows(2))
            .unwrap()
            .to_text();
        for bad in [
            "cartridge save eeprom-0512 television ntsc clock no",
            "cartridge save eeprom-0 television ntsc clock no",
            "cartridge save eeprom television ntsc clock no",
            "cartridge save flashram-131072 television ntsc clock no",
            "cartridge save none television mpal clock no",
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
            &script(2),
            &paks,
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
        let plain =
            Movie::new(&[3; 32], Render::Off, CART, &script(2), &[], None, &rows(2)).unwrap();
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
}
