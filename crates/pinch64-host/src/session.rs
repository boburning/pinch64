// SPDX-License-Identifier: GPL-3.0-or-later

//! Session contracts: what the peers of one synchronized session must agree
//! on before any of them boots.
//!
//! ```text
//! pinch64-session-contract 4
//! core SHA256
//! host SHA256
//! render off|1|2
//! renderer none|SHA256
//! timing NAME VERSION
//! rsp reference|native
//! cartridge save KIND television ntsc|pal|mpal clock no|yes
//! program SHA256
//! patches none|SHA256...
//! cheats none|CODE[, CODE...]
//! start boot ...
//! ports none|PORT...
//! timeline predict|delay REQUESTS
//! ```
//!
//! Every line comes once, in this order, in the spelling its writer uses,
//! each ending in a line feed, so two contracts agree exactly when their
//! texts are equal.
//!
//! - `core` is the core's [snapshot schema](pinch64_core::snapshot_schema),
//!   which identifies its sources and features. `host` is [`host_build`]:
//!   this crate's sources and features, which run the session's requests
//!   and restores, with the renderer boundary's Rust sources when built with
//!   `rdp`. `renderer` is `none` when nothing is rendered, else
//!   [`renderer_build`], the native sources the renderer was compiled from.
//!   Until other builds are shown to run the same machine, peers run the
//!   same sources. No line identifies the compiler, the adapter that
//!   supplies the inputs, or the Vulkan device and driver.
//! - `render` and `cartridge` are a [movie](crate::movie)'s lines: whether
//!   RDP work is rendered and at which launch scale, since rendering writes
//!   guest memory, and what the core resolved from the image's header and
//!   tables. `timing` names the [timing profile](TimingProfile) that the
//!   session asks for: another one, or another version of it, gives the guest
//!   other timing. `rsp` is what runs the RSP: both are meant to run the same
//!   machine, but peers use the same one until that is qualified across peers.
//! - `program` is the SHA-256 of the canonical image that boots, after any
//!   patches, and `patches` the SHA-256 of each applied patch file in order.
//!   Two patch sets that give the same bytes still differ: initially, peers
//!   agree on how the image was made as well as on its bytes.
//! - `cheats` are the active [cheats](crate::cheats) in canonical spelling and
//!   order. Every peer applies them before each request, and none has a
//!   GameShark button. They are written out so that a peer without the cheat
//!   file can take them from here.
//! - `start` is a [script](crate::script) `start boot` line, which binds the
//!   memory choices, the save, the cartridge clock and each controller's
//!   accessory at boot by content.
//! - `ports` lists the controllers connected at the first request, which
//!   stay so for the session.
//! - `timeline` is how the session runs input: every peer predicts late
//!   ports and rolls back, or every peer applies each entry `REQUESTS`
//!   requests late.
//!
//! A contract leaves out what may differ between peers: file names and
//! host paths, the catalog or table versions that chose the hardware (only
//! the result counts), how a host delivers rumble, presentation, and, when
//! peers predict, how late each peer's inputs arrive.

use std::fmt::Write as _;

use pinch64_core::TimingProfile;

use crate::movie::{Cartridge, Render, Timing};
use crate::script::Start;

/// Change `pinch64-room`'s protocol version with it, so that a player who
/// joins another version is told so.
const MAGIC: &str = "pinch64-session-contract 4";

const HOST_BUILD: [u8; 32] = include!(concat!(env!("OUT_DIR"), "/host_build.rs"));

/// The SHA-256 of this crate's sources and enabled features and, in `rdp`
/// builds, of `pinch64-rdp`'s Rust sources: the host code that runs a
/// session's requests.
pub fn host_build() -> [u8; 32] {
    HOST_BUILD
}

/// The renderer's source digest (`pinch64_rdp::SOURCE_DIGEST`), or `None`
/// in a build that cannot render.
pub fn renderer_build() -> Option<[u8; 32]> {
    #[cfg(feature = "rdp")]
    return Some(pinch64_rdp::SOURCE_DIGEST);
    #[cfg(not(feature = "rdp"))]
    None
}

/// The keys of a contract's lines after the first, in order, with what a
/// difference in each means for the player.
const LINES: [(&str, &str); 13] = [
    ("core", "another Pinch64 build or feature set"),
    (
        "host",
        "another build of the host code that runs the session",
    ),
    ("render", "another rendering setting"),
    ("renderer", "another renderer build"),
    ("timing", "another guest timing"),
    ("rsp", "another RSP engine"),
    (
        "cartridge",
        "the cartridge resolves to other hardware (save board, television or clock)",
    ),
    ("program", "another cartridge image"),
    ("patches", "other patches"),
    ("cheats", "other cheats"),
    (
        "start",
        "other boot hardware or media (memory, EEPROM mode, save, clock or Paks)",
    ),
    ("ports", "other connected controllers"),
    (
        "timeline",
        "another input timeline (prediction, or the input delay)",
    ),
];

/// How a session runs its inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timeline {
    /// Late ports are predicted, and wrong predictions rolled back.
    Predict,
    /// Every entry applies this many requests late.
    Delay(u32),
}

impl std::fmt::Display for Timeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Predict => write!(f, "predict"),
            Self::Delay(requests) => write!(f, "delay {requests}"),
        }
    }
}

/// What one peer would boot, as a [`Contract`] text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    lines: [String; 13],
}

/// Everything a peer resolved before boot, from which its contract is made.
pub struct ContractParts<'a> {
    pub core: &'a [u8; 32],
    /// Normally [`host_build`].
    pub host: &'a [u8; 32],
    pub render: Render,
    /// Normally [`renderer_build`] when rendering, else `None`.
    pub renderer: Option<&'a [u8; 32]>,
    /// Of the engine the session asks for.
    pub timing: &'a TimingProfile,
    pub native_rsp: bool,
    pub cartridge: Cartridge,
    /// The canonical SHA-256 of the image that boots, in lower-case hex.
    pub program: &'a str,
    /// Each applied patch file's SHA-256 in lower-case hex, in order.
    pub patches: &'a [String],
    /// The active cheats' [`lines`](crate::cheats::Cheats::lines).
    pub cheats: &'a [String],
    /// A `Start::Boot`.
    pub start: &'a Start,
    pub connected: [bool; 4],
    pub timeline: Timeline,
}

impl Contract {
    pub fn new(parts: &ContractParts) -> Self {
        assert!(
            matches!(parts.start, Start::Boot { .. }),
            "a session boots a cartridge"
        );
        assert_eq!(
            parts.render == Render::Off,
            parts.renderer.is_none(),
            "a renderer is named exactly when the session renders"
        );
        let hex = |key: &str, bytes: &[u8; 32]| {
            let mut line = format!("{key} ");
            for byte in bytes {
                write!(line, "{byte:02x}").expect("writing to a String");
            }
            line
        };
        let list = |items: Vec<String>, between: &str| {
            if items.is_empty() {
                String::from("none")
            } else {
                items.join(between)
            }
        };
        let ports = (1..=4)
            .zip(parts.connected)
            .filter(|&(_, connected)| connected)
            .map(|(port, _)| port.to_string())
            .collect();
        Self {
            lines: [
                hex("core", parts.core),
                hex("host", parts.host),
                format!("render {}", parts.render),
                parts.renderer.map_or_else(
                    || String::from("renderer none"),
                    |bytes| hex("renderer", bytes),
                ),
                format!("timing {}", Timing::of(parts.timing)),
                format!(
                    "rsp {}",
                    if parts.native_rsp {
                        "native"
                    } else {
                        "reference"
                    }
                ),
                parts.cartridge.to_string(),
                format!("program {}", parts.program),
                format!("patches {}", list(parts.patches.to_vec(), " ")),
                format!("cheats {}", list(parts.cheats.to_vec(), ", ")),
                parts.start.to_string(),
                format!("ports {}", list(ports, " ")),
                format!("timeline {}", parts.timeline),
            ],
        }
    }

    /// The same session with another timeline.
    pub fn with_timeline(mut self, timeline: Timeline) -> Self {
        *self.lines.last_mut().expect("the timeline's line") = format!("timeline {timeline}");
        self
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("{MAGIC}\n");
        for line in &self.lines {
            text.push_str(line);
            text.push('\n');
        }
        text
    }

    /// Read a contract another peer wrote. Only the form is checked here:
    /// [`Contract::differences`] compares the values.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.contains('\r') || !text.ends_with('\n') {
            return Err(String::from(
                "a session contract has line feeds only, after every line",
            ));
        }
        let mut lines = text.lines();
        if lines.next() != Some(MAGIC) {
            return Err(format!(
                "not a session contract: the first line must be `{MAGIC}`"
            ));
        }
        let mut found = Vec::with_capacity(LINES.len());
        for (number, (key, _)) in (2..).zip(LINES) {
            let line = lines
                .next()
                .ok_or_else(|| format!("line {number}: expected a `{key}` line"))?;
            match line.split_once(' ') {
                Some((word, value))
                    if word == key && !value.is_empty() && value.trim() == value =>
                {
                    found.push(line.to_owned());
                }
                _ => return Err(format!("line {number}: expected `{key} ...`")),
            }
        }
        if lines.next().is_some() {
            return Err(format!("line {}: the contract has ended", LINES.len() + 2));
        }
        Ok(Self {
            lines: found.try_into().expect("one line per key"),
        })
    }

    /// The value of the line `key`.
    fn value(&self, key: &str) -> &str {
        let index = LINES
            .iter()
            .position(|&(name, _)| name == key)
            .expect("a contract line's key");
        &self.lines[index][key.len() + 1..]
    }

    /// The active cheats, one code per line for
    /// [`Cheats::parse_entry`](crate::cheats::Cheats::parse_entry), which
    /// checks them: [`Contract::parse`] does not. Empty without cheats.
    pub fn cheats(&self) -> String {
        match self.value("cheats") {
            "none" => String::new(),
            codes => codes.replace(", ", "\n"),
        }
    }

    /// The SHA-256 in hex of the cartridge save that the session starts
    /// with, if any. [`Contract::parse`] does not check it.
    pub fn save(&self) -> Option<&str> {
        let mut words = self.value("start").split(' ');
        words.find(|&word| word == "save")?;
        words.next()
    }

    /// The SHA-256 in hex of the contents of the Controller Pak in controller
    /// 1, if any. [`Contract::parse`] does not check it.
    pub fn pak(&self) -> Option<&str> {
        let words = self.value("start").split(' ');
        let mut first = words.take_while(|&word| word != "port");
        first.find(|&word| word == "pak")?;
        first.next()
    }

    /// The controllers connected for the session, or `None` if the line,
    /// which [`Contract::parse`] does not check, is not one this crate
    /// writes.
    pub fn connected(&self) -> Option<[bool; 4]> {
        let mut connected = [false; 4];
        let value = self.value("ports");
        if value == "none" {
            return Some(connected);
        }
        let mut last = 0;
        for port in value.split(' ') {
            let port = match port {
                "1" => 1,
                "2" => 2,
                "3" => 3,
                "4" => 4,
                _ => return None,
            };
            if port <= last {
                return None;
            }
            connected[port - 1] = true;
            last = port;
        }
        Some(connected)
    }

    /// How the session runs its inputs, or `None` if the line is not one
    /// this crate writes.
    pub fn timeline(&self) -> Option<Timeline> {
        let value = self.value("timeline");
        let timeline = match value.strip_prefix("delay ") {
            Some(requests) => Timeline::Delay(requests.parse().ok()?),
            None => Timeline::Predict,
        };
        (timeline.to_string() == value).then_some(timeline)
    }

    /// Why a session between this peer and `peer` must not start: one
    /// sentence per line that differs, or nothing when they agree. Of a line
    /// with many cheats or patches it has only the start.
    pub fn differences(&self, peer: &Self) -> Vec<String> {
        const SHOWN: usize = 400;
        let short = |line: &str| match line.char_indices().nth(SHOWN) {
            Some((end, _)) => format!("{}… ({} bytes)", &line[..end], line.len()),
            None => line.to_owned(),
        };
        LINES
            .iter()
            .zip(self.lines.iter().zip(&peer.lines))
            .filter(|(_, (ours, theirs))| ours != theirs)
            .map(|((_, what), (ours, theirs))| {
                let (ours, theirs) = (short(ours), short(theirs));
                format!("{what}: here `{ours}`, the peer `{theirs}`")
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Pak;
    use pinch64_core::EepromMode;

    fn start(expansion_pak: bool, pak: Option<Pak>) -> Start {
        Start::Boot {
            expansion_pak,
            console: Default::default(),
            eeprom_mode: EepromMode::Timed,
            save: None,
            clock: None,
            pak,
            ports: [None, Some(Pak::Rumble), None],
        }
    }

    fn contract(start: &Start, patches: &[String], connected: [bool; 4]) -> Contract {
        Contract::new(&ContractParts {
            core: &[0xab; 32],
            host: &[0x12; 32],
            render: Render::Off,
            renderer: None,
            timing: &pinch64_core::Engine::Exact.timing_profile(),
            native_rsp: false,
            cartridge: Cartridge {
                save: None,
                television: pinch64_core::Television::Ntsc,
                clock: false,
            },
            program: &"cd".repeat(32),
            patches,
            cheats: &["81001000 0063".into(), "D0001000 0001".into()],
            start,
            connected,
            timeline: Timeline::Delay(3),
        })
    }

    #[test]
    fn a_contract_reads_back_as_written() {
        let start = start(true, Some(Pak::Controller("ef".repeat(32))));
        let ours = contract(&start, &["01".repeat(32)], [true, true, false, false]);
        let text = ours.to_text();
        assert_eq!(
            text,
            format!(
                "pinch64-session-contract 4\ncore {}\nhost {}\nrender off\nrenderer none\n\
                 timing exact 1\nrsp reference\n\
                 cartridge save none television ntsc clock no\nprogram {}\n\
                 patches {}\ncheats 81001000 0063, D0001000 0001\nstart boot expansion-pak pak {} port 3 rumble\nports 1 2\n\
                 timeline delay 3\n",
                "ab".repeat(32),
                "12".repeat(32),
                "cd".repeat(32),
                "01".repeat(32),
                "ef".repeat(32),
            )
        );
        let read = Contract::parse(&text).unwrap();
        assert_eq!(read, ours);
        assert!(read.differences(&ours).is_empty());
        assert_eq!(read.cheats(), "81001000 0063\nD0001000 0001");
        assert_eq!(read.pak(), Some(&*"ef".repeat(32)));
        let bare = text.replace("81001000 0063, D0001000 0001", "none");
        assert_eq!(Contract::parse(&bare).unwrap().cheats(), "");
        let none = contract(&start, &[], [false; 4]).to_text();
        assert!(none.contains("\npatches none\n") && none.contains("\nports none\n"));
    }

    #[test]
    fn a_contract_names_only_the_cartridge_save_as_its_save() {
        let transfer = Pak::Transfer {
            rom: "01".repeat(32),
            save: Some("02".repeat(32)),
        };
        let mut start = start(true, Some(transfer));
        assert_eq!(contract(&start, &[], [true; 4]).save(), None);
        let Start::Boot { save, .. } = &mut start else {
            unreachable!()
        };
        *save = Some("03".repeat(32));
        let text = contract(&start, &[], [true; 4]).to_text();
        let read = Contract::parse(&text).unwrap();
        assert_eq!(read.save(), Some(&*"03".repeat(32)));
        assert_eq!(read.pak(), None);
        // Another controller's is not controller 1's.
        let elsewhere = text.replace(" rumble", &format!(" pak {}", "04".repeat(32)));
        assert_ne!(elsewhere, text);
        assert_eq!(Contract::parse(&elsewhere).unwrap().pak(), None);
    }

    #[test]
    fn ports_and_timeline_read_back_only_as_written() {
        let start = start(false, None);
        for connected in [[false; 4], [true, false, true, false], [true; 4]] {
            let contract = contract(&start, &[], connected);
            assert_eq!(contract.connected(), Some(connected));
            assert_eq!(contract.timeline(), Some(Timeline::Delay(3)));
        }
        let text = contract(&start, &[], [true, true, false, false]).to_text();
        let changed = |from: &str, to: &str| Contract::parse(&text.replace(from, to)).unwrap();
        assert_eq!(
            changed("timeline delay 3", "timeline predict").timeline(),
            Some(Timeline::Predict)
        );
        for other in ["2 1", "1 1", "1  2", "5", "0", "1 none", "+1"] {
            let contract = changed("ports 1 2", &format!("ports {other}"));
            assert_eq!(contract.connected(), None, "{other}");
        }
        for other in ["delay 03", "delay +3", "delay -1", "delay 4294967296", "x"] {
            let contract = changed("timeline delay 3", &format!("timeline {other}"));
            assert_eq!(contract.timeline(), None, "{other}");
        }
    }

    #[test]
    fn room_requires_the_same_console_even_when_the_header_already_matches() {
        let ordinary = start(false, None);
        let ours = contract(&ordinary, &[], [true; 4]);
        let mut explicit = ordinary.clone();
        let Start::Boot { console, .. } = &mut explicit else {
            unreachable!()
        };
        console.tv = pinch64_core::TvChoice::Ntsc;
        let selected = contract(&explicit, &[], [true; 4]);
        let peer = Contract::parse(&selected.to_text()).unwrap();
        assert_eq!(peer, selected);
        let differences = ours.differences(&peer);
        assert_eq!(differences.len(), 1);
        assert!(differences[0].contains("console auto ntsc"));
    }

    #[test]
    fn each_difference_is_named() {
        let ours = contract(&start(false, None), &[], [true, true, false, false]);
        let theirs = contract(
            &start(true, Some(Pak::Rumble)),
            &["01".repeat(32)],
            [true, false, false, false],
        );
        let differences = ours.differences(&theirs);
        assert_eq!(differences.len(), 3, "{differences:?}");
        assert!(differences[0].starts_with("other patches: here `patches none`"));
        assert!(differences[1].starts_with("other boot hardware or media"));
        assert!(
            differences[1].ends_with("the peer `start boot expansion-pak rumble port 3 rumble`")
        );
        assert!(differences[2].starts_with("other connected controllers: here `ports 1 2`"));
    }

    #[test]
    fn a_long_difference_is_cut() {
        let start = start(false, None);
        let ours = contract(&start, &["01".repeat(32)], [true; 4]);
        let theirs = contract(&start, &vec!["01".repeat(32); 1000], [true; 4]);
        let [difference] = &ours.differences(&theirs)[..] else {
            panic!("only the patches differ");
        };
        assert!(difference.ends_with("… (65007 bytes)`") && difference.len() < 1000);
    }

    #[test]
    fn a_contract_must_have_every_line_in_order_once() {
        let text = contract(&start(false, None), &[], [true; 4]).to_text();
        let lines: Vec<&str> = text.lines().collect();
        let refused = |text: String| Contract::parse(&text).unwrap_err();
        assert!(refused(text.replacen("contract 4", "contract 3", 1)).contains("first line"));
        // A line missing, two swapped, one repeated, one extra.
        assert!(
            refused(lines[..13].join("\n") + "\n").contains("line 14: expected a `timeline` line")
        );
        let mut swapped = lines.clone();
        swapped.swap(1, 2);
        assert!(refused(swapped.join("\n") + "\n").contains("line 2: expected `core ...`"));
        assert!(refused(format!("{text}ports 1\n")).contains("line 15: the contract has ended"));
        assert!(refused(text.replace('\n', "\r\n")).contains("line feeds only"));
        assert!(refused(text.trim_end().to_owned()).contains("line feeds only"));
        assert!(refused(text.replace("render off", "render ")).contains("line 4"));
        assert!(refused(text.replace("render off", "render  off")).contains("line 4"));
    }
}
