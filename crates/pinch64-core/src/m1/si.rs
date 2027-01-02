// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(test)]
mod bio_sensor_tests;
mod cartridge_clock;
mod cic;
mod controller_pak;
mod eeprom;
mod game_boy;
mod game_boy_clock;
mod joybus;
mod mouse;
#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod poll_tests;
mod snap_station;
#[cfg(test)]
mod snap_station_tests;
mod transfer_pak;
mod voice;
#[cfg(test)]
mod voice_tests;

use crate::{GuestTime, PhysicalAddress, dp::DmaSpan, rdp_footprint::Access, ri::RdramMap};
pub use cartridge_clock::CartridgeClock;
use cartridge_clock::JoybusClock;
pub use controller_pak::CONTROLLER_PAK_BYTES;
use controller_pak::ControllerPak;
use eeprom::Eeprom;
pub use game_boy::{GameBoyCartridge, GameBoyCartridgeError, GameBoyMapper};
pub use game_boy_clock::{GUEST_TICKS_PER_SECOND, GameBoyClock};
pub use mouse::{MOUSE_BUTTONS, MouseInput};
use snap_station::SnapStation;
pub use snap_station::SnapStationStatus;
pub use voice::{Utterance, VoiceOutcomes};

const PIF_ROM_ADDRESS: u32 = 0x1fc0_0000;
const PIF_RAM_ADDRESS: u32 = PIF_ROM_ADDRESS + crate::machine::PIF_ROM_BYTES as u32;
const PIF_BYTES: usize = 64;
const RDRAM_BEAT_BYTES: usize = 8;
// Interpolate the Accu64 #553–556 first-data to IRQ interval of
// approximately 1,344 Count over seven gaps. One Count is two ticks.
const POLL_BEAT_TICKS: u64 = 384;

/// CPU ticks from a timed WR64B store until SI busy clears and raw MI.SI
/// rises. Accu64 1feb217 docs/qualification/si.md brackets WR64B issue to
/// raw MI.SI at 2,294..2,410 Count (#589, L1438), 2,300..2,938 (#585 WRITE)
/// and 2,317..3,129 (#585 STATUS, L213-215), with busy and IRQ coinciding.
/// The common range is 4,634..4,820 ticks. Use 2,350 Count, which pinned
/// Mupen64Plus (2,348..2,355) and ares (2,367..2,394) also bracket.
const UPLOAD_IRQ_TICKS: u64 = 4_700;

/// CPU ticks from the start of a timed upload until the PIF releases PIF RAM
/// reads and a further upload. In the same captures a fresh LW issued just
/// after ACK returns 4,121..4,248 Count after the offer (si.md L511-516).
/// Less the model's settled PIF RAM load of 2,000 ticks, the release lies at
/// 6,242..6,496 ticks. n64-systembench averages 4,065 RCP cycles (6,098
/// ticks) per upload over ten back-to-back runs timed to busy clear, less
/// the fastest (the first) and the slowest. Each later upload is issued roughly
/// 120..300 ticks after the previous busy clear, which puts the release at
/// 6,218..6,398 ticks. Use 6,320, in both ranges. No capture times a WR4B
/// before a WR64B, so a WR4B hold does not delay an upload.
const UPLOAD_HOLD_TICKS: u64 = 6_320;
const LAST_BEAT: usize = PIF_BYTES / RDRAM_BEAT_BYTES - 1;
const CONFIGURE_JOYBUS: u8 = 1;
const CIC_CHALLENGE: u8 = 2;
const TERMINATE_BOOT: u8 = 8;

/// Joybus button bits and the two signed analog axes of a standard controller.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ControllerState {
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

impl ControllerState {
    fn reply(self) -> [u8; 4] {
        let [high, low] = self.buttons.to_be_bytes();
        [high, low, self.x as u8, self.y as u8]
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
enum Joybus {
    #[default]
    Diagnostic,
    Cartridge(Box<CartridgeJoybus>),
}

/// One explicit action on a standard controller slot. Insertion borrows
/// the source so a refused action never consumes the caller's card.
#[derive(Clone, Copy)]
pub enum PakChange<'a> {
    Remove,
    InsertController(&'a [u8; CONTROLLER_PAK_BYTES]),
    InsertRumble,
}

/// The slot and all pending guest operations are unchanged on refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PakChangeError {
    InvalidPort,
    Unavailable,
    Busy,
    Occupied,
    Empty,
    TransferPak,
}

/// An accessory for a controller's Pak slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accessory {
    /// A Controller Pak with these committed contents.
    ControllerPak(Box<[u8; CONTROLLER_PAK_BYTES]>),
    /// A Rumble Pak, its motor stopped.
    RumblePak,
    /// A Transfer Pak, unpowered, with this Game Boy cartridge or none. An
    /// MBC3 clock counts on from the insertion; settle a copy taken out of a
    /// machine with [`GameBoyCartridge::settle_clock`] first.
    TransferPak(Option<GameBoyCartridge>),
    /// A SETA Bio Sensor whose synthetic pulse beats this many times a
    /// minute of guest time, from its insertion; zero never beats.
    BioSensor { beats_per_minute: u16 },
    /// A Pokémon Snap Station's console link, at this print step with this
    /// many photos shown, as it stays through a console reset. A new
    /// station starts at step 0 with no photos.
    SnapStation { step: u8, photos_shown: u32 },
}

/// A standard controller in port 2, 3 or 4.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Controller {
    input: ControllerState,
    origin: [i8; 2],
    address_error: bool,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Poll {
    time: GuestTime,
    reply: [u8; 4],
    received: usize,
}

impl Poll {
    fn observed(&self) -> (GuestTime, &[u8]) {
        (self.time, &self.reply[..self.received])
    }
}

#[derive(Clone, Copy)]
struct PollStart {
    first: Poll,
    count: u64,
}

/// Connected Joybus reads of one cartridge controller in an observation
/// window. Each sample gives the RD64B issue tick and bytes the PIF received.
pub struct ControllerPolls<'a> {
    pub count: u64,
    pub first: (GuestTime, &'a [u8]),
    pub last: (GuestTime, &'a [u8]),
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct CartridgeJoybus {
    // Diagnostic history only. Like the sampled input it follows in-memory
    // snapshots, but it cannot affect continuation and is not fingerprinted.
    last_polls: [Option<Poll>; joybus::PORTS],
    // A diagnostic window starts explicitly, including after a restore.
    // Reuse the historical last reply instead of collecting a log.
    #[serde(skip)]
    poll_window: Option<Box<[Option<PollStart>; joybus::PORTS]>>,
    eeprom: Option<Eeprom>,
    clock: Option<JoybusClock>,
    controller_pak: Option<ControllerPak>,
    controller_address_error: bool,
    controller_origin: [i8; 2],
    controller_unplugged: bool,
    // Ports 2–4. Port 1 shares the sample stored in Si with the diagnostic.
    controllers: [Option<Controller>; joybus::PORTS - 1],
    // The Pak slots of ports 2–4. A slot keeps its accessory while its port
    // is empty, as a Pak stays in an unplugged controller.
    paks: [Option<ControllerPak>; joybus::PORTS - 1],
    // The last configure no longer parsed when it committed.
    configure_refused: bool,
    // Busy DMA rejects retargets and either DMA start. ACK leaves this set.
    dma_error: bool,
    // Timed WR64B can finish before the PIF finishes preparing a reply.
    joybus_ready: Option<u64>,
    written_words: u16,
    layout: Option<joybus::PacketLayout>,
    word_write: Option<WordWrite>,
    // A direct RAM read can still be held after WR4B idle and IRQ.
    direct_read_ready: Option<u64>,
    // After a timed upload's IRQ the PIF holds a further upload until this tick.
    upload_hold: Option<u64>,
    awaiting_boot_termination: bool,
    // A CIC-NUS-6105/7105 answers the PIF challenge command.
    x105_challenge: bool,
    // A Voice Recognition Unit and its port, 1–3 for ports 2–4. That port
    // has no controller while the unit is there.
    voice: Option<(usize, Box<voice::Voice>)>,
    // An N64 Mouse and its port, 0–3. That port has no controller and no
    // Pak while the mouse is there.
    mouse: Option<(usize, mouse::Mouse)>,
}

impl CartridgeJoybus {
    /// Which controller ports have a standard controller.
    fn connected(&self) -> [bool; joybus::PORTS] {
        let [second, third, fourth] = self.controllers.each_ref().map(Option::is_some);
        let mut connected = [!self.controller_unplugged, second, third, fourth];
        // A mouse answers polls as a controller does.
        if let Some((port, _)) = &self.mouse {
            connected[*port] = true;
        }
        connected
    }

    /// Which ports answer Pak commands: connected controllers. The mouse
    /// answers polls but gives Pak commands no response.
    fn pak_ports(&self) -> [bool; joybus::PORTS] {
        let mut ports = self.connected();
        if let Some((port, _)) = &self.mouse {
            ports[*port] = false;
        }
        ports
    }

    /// Whether `port` holds the Voice Recognition Unit or the mouse, which
    /// take no controller and have no Pak slot.
    fn holds_other_device(&self, port: usize) -> bool {
        self.voice.as_ref().is_some_and(|(voice, _)| *voice == port)
            || self.mouse.as_ref().is_some_and(|(mouse, _)| *mouse == port)
    }

    /// The device in each controller port.
    fn ports(&self) -> [joybus::PortDevice; joybus::PORTS] {
        let mut ports = self.connected().map(|connected| {
            if connected {
                joybus::PortDevice::Controller
            } else {
                joybus::PortDevice::Empty
            }
        });
        if let Some((port, _)) = &self.voice {
            ports[*port] = joybus::PortDevice::Voice;
        }
        if let Some((port, _)) = &self.mouse {
            ports[*port] = joybus::PortDevice::Mouse;
        }
        ports
    }

    fn cartridge_devices(&self) -> joybus::CartridgeDevices {
        joybus::CartridgeDevices {
            eeprom: self.eeprom.is_some(),
            clock: self.clock.is_some(),
        }
    }

    fn packet_layout(&self, frame: &[u8; PIF_BYTES]) -> Option<joybus::PacketLayout> {
        joybus::packets(frame, self.ports(), self.cartridge_devices())
    }

    fn supports_control(&self, command: u8) -> bool {
        // Bit 3 is a command only while boot waits for termination. In
        // running mode the PIF keeps it as a Joybus flag, which changes
        // timing only together with bit 2. Only an X105 CIC answers the
        // challenge in bit 1.
        let challenge = if self.x105_challenge {
            CIC_CHALLENGE
        } else {
            0
        };
        command & !(CONFIGURE_JOYBUS | challenge | TERMINATE_BOOT) == 0
    }

    /// Reserve preparation only for a full upload configuring a timed request.
    /// A rejected replacement must leave the previous preparation intact.
    fn begin_upload(&mut self, frame: &[u8; PIF_BYTES], due: GuestTime, timed: bool) -> bool {
        let command = frame[PIF_BYTES - 1];
        if !self.supports_control(command) {
            return false;
        }
        let mut ready = None;
        if command & CONFIGURE_JOYBUS != 0 {
            let Some(packets) = self.packet_layout(frame) else {
                return false;
            };
            // Apply TX skip and line reset just as the read will.
            if timed
                && let Some(active) = joybus::prepared_packets(
                    frame,
                    &packets,
                    self.ports(),
                    self.cartridge_devices(),
                )
            {
                let preparation = if joybus::poll(frame, &active).is_some() {
                    // Fresh minus settled four-port RD64B, in CPU ticks.
                    Some(48_400)
                } else if self.eeprom.is_some() {
                    joybus::eeprom_timing(frame, &active).map(|timing| timing.preparation)
                } else {
                    None
                };
                if let Some(ticks) = preparation {
                    let Some(end) = due.ticks().checked_add(ticks) else {
                        return false;
                    };
                    ready = Some(end);
                }
            }
        }
        self.joybus_ready = ready;
        true
    }

    fn apply_control(&mut self, frame: &mut [u8; PIF_BYTES]) {
        let command = frame[PIF_BYTES - 1];
        if command & CONFIGURE_JOYBUS != 0 {
            self.layout = self.packet_layout(frame);
            // The write's issue parsed these bytes. Only a controller
            // connected while it was in flight can make them unsupported.
            self.configure_refused = self.layout.is_none();
        }
        frame[PIF_BYTES - 1] = self.completed_command(command);
        if command & TERMINATE_BOOT != 0 {
            self.awaiting_boot_termination = false;
        }
    }

    fn completed_command(&self, command: u8) -> u8 {
        if command & TERMINATE_BOOT != 0 && self.awaiting_boot_termination {
            0
        } else {
            command & !CONFIGURE_JOYBUS
        }
    }
}

/// One connected controller port during a Joybus exchange.
struct Port<'a> {
    time: GuestTime,
    input: ControllerState,
    origin: &'a mut [i8; 2],
    address_error: &'a mut bool,
    pak: Option<&'a mut ControllerPak>,
}

impl Port<'_> {
    /// Run a parsed controller packet with the qualified poll reply.
    /// Return a sample only when this packet polled the held input.
    fn exchange(self, packet: &mut [u8], reply: &[u8; 4]) -> Option<Poll> {
        match packet[2] {
            1 => {
                let received = joybus::receive(packet, reply);
                *self.address_error = false;
                return Some(Poll {
                    time: self.time,
                    reply: *reply,
                    received,
                });
            }
            2 | 3 => *self.address_error = ControllerPak::exchange(self.pak, packet, self.time),
            joybus::GAME_ID => packet[1] |= 0x80,
            command => {
                if command == joybus::RESET_INFO {
                    *self.origin = [self.input.x, self.input.y];
                }
                let status = self.pak.map_or(2, ControllerPak::status);
                let address_error = std::mem::take(self.address_error);
                joybus::receive(
                    packet,
                    &[0x05, 0x00, status | (u8::from(address_error) << 2)],
                );
            }
        }
        None
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct WordWrite {
    due: GuestTime,
    // The locked ROM still occupies the serial bus without altering PIF RAM.
    ram: Option<(usize, [u8; 4])>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Transfer {
    due: GuestTime,
    #[serde(with = "crate::snapshot::bytes")]
    bytes: [u8; PIF_BYTES],
    // A read commits to RDRAM and a write replaces PIF RAM.
    rdram_destination: Option<usize>,
    timed_upload: bool,
    // For timed polls due is the next publication, including beat zero.
    poll_beat: Option<u8>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Si {
    dram: u32,
    #[serde(with = "crate::snapshot::option_bytes")]
    pif: Option<[u8; PIF_BYTES]>,
    pending: Option<Transfer>,
    interrupt: bool,
    controller: ControllerState,
    sampled_at: Option<GuestTime>,
    joybus: Joybus,
}

impl Si {
    pub(crate) fn cartridge(contents: Option<Box<[u8]>>) -> Self {
        Self {
            joybus: Joybus::Cartridge(Box::new(CartridgeJoybus {
                eeprom: contents.map(Eeprom::new),
                ..CartridgeJoybus::default()
            })),
            ..Self::default()
        }
    }

    /// Put a Joybus clock on the cartridge channel, counting from `time`.
    pub(crate) fn attach_clock(&mut self, clock: CartridgeClock, time: GuestTime) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("the clock uses cartridge SI")
        };
        cartridge.clock = Some(JoybusClock::new(clock, time));
    }

    /// The cartridge clock's state at `time`, or `None` without one.
    pub(crate) fn clock_at(&self, time: GuestTime) -> Option<CartridgeClock> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        cartridge.clock.as_ref().map(|clock| clock.at(time))
    }

    /// Replace the cartridge clock's state as of `time`. Returns `false`
    /// without a clock.
    pub(crate) fn set_clock(&mut self, state: CartridgeClock, time: GuestTime) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        let Some(clock) = &mut cartridge.clock else {
            return false;
        };
        clock.set(state, time);
        true
    }

    /// Answer the PIF challenge command as a CIC-NUS-6105/7105 does.
    pub(crate) fn attach_x105_challenge(&mut self) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("the CIC challenge uses cartridge SI")
        };
        cartridge.x105_challenge = true;
    }

    pub(crate) fn enter_cold_handoff(&mut self, eeprom_mode: crate::EepromMode) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("cold IPL3 uses cartridge SI")
        };
        if let Some(eeprom) = &mut cartridge.eeprom {
            eeprom.mode = eeprom_mode;
        }
        // The external RAM starts at zero, and IPL2 and SM5 use the
        // earlier OSInfo and checksum bytes. The final command word is
        // cleared by the time application code can terminate cold boot.
        self.pif = Some([0; PIF_BYTES]);
        cartridge.written_words = 1 << (PIF_BYTES / 4 - 1);
        cartridge.awaiting_boot_termination = true;
    }

    pub(crate) fn eeprom_mode(&self) -> Option<crate::EepromMode> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.eeprom.as_ref().map(|eeprom| eeprom.mode),
            Joybus::Diagnostic => None,
        }
    }

    pub(crate) fn eeprom_contents(&self) -> Option<&[u8]> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.eeprom.as_ref().map(Eeprom::contents),
            Joybus::Diagnostic => None,
        }
    }

    pub(crate) fn eeprom_programming(&self) -> bool {
        matches!(&self.joybus, Joybus::Cartridge(cartridge)
            if cartridge.eeprom.as_ref().and_then(Eeprom::next_due).is_some())
    }

    pub(crate) fn attach_controller_pak(&mut self, contents: Box<[u8; CONTROLLER_PAK_BYTES]>) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("Controller Pak is attached only to cartridge SI")
        };
        cartridge.controller_pak = Some(ControllerPak::new(contents));
    }

    pub(crate) fn attach_rumble_pak(&mut self) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("Rumble Pak is attached only to cartridge SI")
        };
        cartridge.controller_pak = Some(ControllerPak::rumble());
    }

    pub(crate) fn attach_bio_sensor(&mut self, beats_per_minute: u16, time: GuestTime) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("Bio Sensor is attached only to cartridge SI")
        };
        cartridge.controller_pak = Some(ControllerPak::bio_sensor(beats_per_minute, time));
    }

    pub(crate) fn attach_snap_station(&mut self, step: u8, photos_shown: u32) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("Snap Station is attached only to cartridge SI")
        };
        cartridge.controller_pak = Some(ControllerPak::snap_station(SnapStation::after_reset(
            step,
            photos_shown,
        )));
    }

    pub(crate) fn attach_transfer_pak(
        &mut self,
        game_boy: Option<GameBoyCartridge>,
        time: GuestTime,
    ) {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("Transfer Pak is attached only to cartridge SI")
        };
        cartridge.controller_pak = Some(ControllerPak::transfer(game_boy, time));
    }

    /// Whether port 1 holds a Transfer Pak, and its Game Boy cartridge if
    /// it has one.
    pub(crate) fn transfer_pak(&self) -> Option<Option<&GameBoyCartridge>> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        let pak = cartridge.controller_pak.as_ref()?;
        pak.is_transfer_pak().then(|| pak.game_boy_cartridge())
    }

    /// Update occupancy and held input. A newly connected controller starts
    /// with a centered origin and no address error.
    pub(crate) fn set_cartridge_controller(
        &mut self,
        port: usize,
        input: Option<ControllerState>,
    ) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        if cartridge
            .mouse
            .as_ref()
            .is_some_and(|(mouse, _)| *mouse == port)
        {
            // The mouse holds the port: it stays empty of controllers.
            return input.is_none();
        }
        if port == 0 {
            let unplugged = input.is_none();
            if cartridge.controller_unplugged != unplugged {
                cartridge.controller_unplugged = unplugged;
                cartridge.controller_origin = [0; 2];
                cartridge.controller_address_error = false;
                if let Some(pak) = &mut cartridge.controller_pak {
                    pak.power_cycle();
                }
            }
            self.controller = input.unwrap_or_default();
            return true;
        }
        if cartridge
            .voice
            .as_ref()
            .is_some_and(|(voice, _)| *voice == port)
        {
            // The unit holds the port: it stays empty of controllers.
            return input.is_none();
        }
        let Some(slot) = port
            .checked_sub(1)
            .and_then(|index| cartridge.controllers.get_mut(index))
        else {
            return false;
        };
        match (slot.as_mut(), input) {
            (Some(controller), Some(input)) => controller.input = input,
            (connected, input) => {
                // Plugging a controller in or out cycles its power: its Pak
                // reports insertion again and a Rumble Pak's motor stops, as
                // ares latches and stops them in `connect` and `disconnect`.
                if connected.is_some() != input.is_some()
                    && let Some(pak) = &mut cartridge.paks[port - 1]
                {
                    pak.power_cycle();
                }
                *slot = input.map(|input| Controller {
                    input,
                    ..Controller::default()
                });
            }
        }
        true
    }

    /// Plug a Voice Recognition Unit, reset and with an empty dictionary,
    /// into port 2, 3 or 4 (`port` 1–3) in place of its controller. Returns
    /// `false`, changing nothing, for another port, with a unit already
    /// plugged in, or while that port has a controller.
    pub(crate) fn attach_voice(&mut self, port: usize) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        // The unit has no Pak slot, so the port's slot must be empty too.
        let free = port.checked_sub(1).is_some_and(|index| {
            cartridge
                .controllers
                .get(index)
                .is_some_and(Option::is_none)
                && cartridge.paks[index].is_none()
        });
        if !free || cartridge.voice.is_some() || cartridge.holds_other_device(port) {
            return false;
        }
        cartridge.voice = Some((port, Box::default()));
        true
    }

    /// Plug an N64 Mouse, with no motion and no buttons held, into `port`
    /// (0–3), unplugging the controller there. Returns `false`, changing
    /// nothing, for another port, with a mouse already plugged in, or while
    /// that port has a Pak or the Voice Recognition Unit.
    pub(crate) fn attach_mouse(&mut self, port: usize) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        // The mouse has no Pak slot, so the port's slot must be empty too.
        let slot_empty = match port {
            0 => cartridge.controller_pak.is_none(),
            1..joybus::PORTS => cartridge.paks[port - 1].is_none(),
            _ => false,
        };
        if !slot_empty || cartridge.mouse.is_some() || cartridge.holds_other_device(port) {
            return false;
        }
        assert!(self.set_cartridge_controller(port, None));
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            unreachable!("checked above");
        };
        cartridge.mouse = Some((port, mouse::Mouse::default()));
        true
    }

    /// Hold the mouse's buttons and add its motion. Returns `false` without
    /// a mouse.
    pub(crate) fn move_mouse(&mut self, input: MouseInput) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        let Some((_, mouse)) = &mut cartridge.mouse else {
            return false;
        };
        mouse.apply(input);
        true
    }

    /// The port of the mouse, 0–3, or `None` without one.
    pub(crate) fn mouse_port(&self) -> Option<usize> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.mouse.as_ref().map(|(port, _)| *port),
            Joybus::Diagnostic => None,
        }
    }

    fn voice_unit(&mut self) -> Option<&mut voice::Voice> {
        match &mut self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.voice.as_mut().map(|(_, voice)| &mut **voice),
            Joybus::Diagnostic => None,
        }
    }

    /// Give the listening unit what the player said. See
    /// [`voice::Voice::hear`].
    pub(crate) fn hear(&mut self, utterance: Utterance) -> bool {
        self.voice_unit().is_some_and(|voice| voice.hear(utterance))
    }

    /// The unit's dictionary words in loading order, or `None` without one.
    pub(crate) fn voice_words(&self) -> Option<&[Box<[u8]>]> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => {
                cartridge.voice.as_ref().map(|(_, voice)| voice.words())
            }
            Joybus::Diagnostic => None,
        }
    }

    /// What became of the utterances the unit heard, or `None` without one.
    pub(crate) fn voice_outcomes(&self) -> Option<VoiceOutcomes> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => {
                cartridge.voice.as_ref().map(|(_, voice)| voice.outcomes())
            }
            Joybus::Diagnostic => None,
        }
    }

    /// The port of the unit, 1–3 for ports 2–4, or `None` without one.
    pub(crate) fn voice_port(&self) -> Option<usize> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.voice.as_ref().map(|(port, _)| *port),
            Joybus::Diagnostic => None,
        }
    }

    /// Whether the unit is listening and has heard nothing yet.
    pub(crate) fn voice_listening(&self) -> bool {
        matches!(&self.joybus, Joybus::Cartridge(cartridge)
            if cartridge.voice.as_ref().is_some_and(|(_, voice)| voice.listening()))
    }

    pub(crate) fn pak_bus_idle(&self) -> bool {
        matches!(&self.joybus, Joybus::Cartridge(_)) && !self.bus_busy()
    }

    pub(crate) fn change_pak(
        &mut self,
        port: usize,
        change: PakChange<'_>,
    ) -> Result<Option<Box<[u8; CONTROLLER_PAK_BYTES]>>, PakChangeError> {
        let busy = self.bus_busy();
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return Err(PakChangeError::Unavailable);
        };
        if busy {
            return Err(PakChangeError::Busy);
        }
        if cartridge.holds_other_device(port) {
            // The Voice Recognition Unit and the mouse have no Pak slot.
            return Err(PakChangeError::InvalidPort);
        }
        let slot = match port {
            0 => &mut cartridge.controller_pak,
            _ => cartridge
                .paks
                .get_mut(port - 1)
                .ok_or(PakChangeError::InvalidPort)?,
        };
        if slot.as_ref().is_some_and(ControllerPak::is_transfer_pak) {
            return Err(PakChangeError::TransferPak);
        }
        match change {
            PakChange::Remove => {
                let old = slot.take().ok_or(PakChangeError::Empty)?;
                return Ok(old.into_contents());
            }
            _ if slot.is_some() => return Err(PakChangeError::Occupied),
            PakChange::InsertController(bytes) => {
                *slot = Some(ControllerPak::new(Box::new(*bytes)))
            }
            PakChange::InsertRumble => *slot = Some(ControllerPak::rumble()),
        }
        Ok(None)
    }

    /// Insert, replace or remove the accessory in port 2, 3 or 4 (`port`
    /// 1–3). An inserted accessory reports its insertion on the next status
    /// request its controller answers. A Game Boy cartridge's timer and a
    /// Bio Sensor's pulse count from guest `time`.
    pub(crate) fn set_extra_pak(
        &mut self,
        port: usize,
        accessory: Option<Accessory>,
        time: GuestTime,
    ) -> bool {
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            return false;
        };
        if cartridge.holds_other_device(port) {
            // The Voice Recognition Unit and the mouse have no Pak slot.
            return false;
        }
        let Some(slot) = port
            .checked_sub(1)
            .and_then(|index| cartridge.paks.get_mut(index))
        else {
            return false;
        };
        *slot = accessory.map(|accessory| match accessory {
            Accessory::ControllerPak(contents) => ControllerPak::new(contents),
            Accessory::RumblePak => ControllerPak::rumble(),
            Accessory::TransferPak(cartridge) => ControllerPak::transfer(cartridge, time),
            Accessory::BioSensor { beats_per_minute } => {
                ControllerPak::bio_sensor(beats_per_minute, time)
            }
            Accessory::SnapStation { step, photos_shown } => {
                ControllerPak::snap_station(SnapStation::after_reset(step, photos_shown))
            }
        });
        true
    }

    pub(crate) fn same_eeprom_progress(&self, other: &Self) -> bool {
        // Include the latched write, even before the committed bytes change.
        matches!((&self.joybus, &other.joybus),
            (Joybus::Cartridge(a), Joybus::Cartridge(b)) if a.eeprom == b.eeprom)
    }

    /// Whether both have the same Pak hardware on every port, and a Voice
    /// Recognition Unit and a mouse each in the same port or none.
    pub(crate) fn same_cartridge_paks(&self, other: &Self) -> bool {
        let (Joybus::Cartridge(a), Joybus::Cartridge(b)) = (&self.joybus, &other.joybus) else {
            return false;
        };
        // A disconnected controller still owns its Pak.
        fn slots(bus: &CartridgeJoybus) -> impl Iterator<Item = &Option<ControllerPak>> {
            std::iter::once(&bus.controller_pak).chain(&bus.paks)
        }
        let port = |bus: &CartridgeJoybus| {
            (
                bus.voice.as_ref().map(|(port, _)| *port),
                bus.mouse.as_ref().map(|(port, _)| *port),
            )
        };
        port(a) == port(b)
            && slots(a).zip(slots(b)).all(|pair| match pair {
                (None, None) => true,
                (Some(left), Some(right)) => left.same_hardware(right),
                _ => false,
            })
    }

    /// Insert or remove Rumble Paks in ports 2–4 so that the same of them
    /// hold one as in `live`. A slot with another accessory and a port with
    /// another device stay as they are.
    pub(crate) fn match_rumble_paks(&mut self, live: &Self, time: GuestTime) {
        for port in 1..4 {
            let rumble = |si: &Self| si.extra_pak(port).is_some_and(|pak| pak.motor().is_some());
            match (rumble(self), rumble(live)) {
                (false, true) if self.extra_pak(port).is_none() => {
                    self.set_extra_pak(port, Some(Accessory::RumblePak), time);
                }
                (true, false) => {
                    self.set_extra_pak(port, None, time);
                }
                _ => {}
            }
        }
    }

    /// Supply every Game Boy ROM that decoded state names from `live`, the
    /// restoring machine's SI. Refuses a cartridge `live` does not hold in
    /// the same slot.
    pub(crate) fn adopt_game_boy_roms(&mut self, live: &Self) -> bool {
        let Joybus::Cartridge(saved) = &mut self.joybus else {
            return true;
        };
        let live = match &live.joybus {
            Joybus::Cartridge(live) => Some(live),
            Joybus::Diagnostic => None,
        };
        let saved = std::iter::once(&mut saved.controller_pak).chain(&mut saved.paks);
        saved.enumerate().all(|(slot, pak)| {
            let live = live.and_then(|live| match slot {
                0 => live.controller_pak.as_ref(),
                port => live.paks.get(port - 1)?.as_ref(),
            });
            pak.as_mut().is_none_or(|pak| pak.adopt_game_boy_rom(live))
        })
    }

    fn extra_pak(&self, port: usize) -> Option<&ControllerPak> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        cartridge.paks.get(port.checked_sub(1)?)?.as_ref()
    }

    /// Whether port 2, 3 or 4 (`port` 1–3) holds a Transfer Pak, and its
    /// Game Boy cartridge if it has one.
    pub(crate) fn extra_transfer_pak(&self, port: usize) -> Option<Option<&GameBoyCartridge>> {
        let pak = self.extra_pak(port)?;
        pak.is_transfer_pak().then(|| pak.game_boy_cartridge())
    }

    /// The beats per minute of a Bio Sensor in controller `port + 1`
    /// (`port` 0–3), or `None` without one there.
    pub(crate) fn bio_sensor(&self, port: usize) -> Option<u16> {
        let pak = match port {
            0 => match &self.joybus {
                Joybus::Cartridge(cartridge) => cartridge.controller_pak.as_ref()?,
                Joybus::Diagnostic => return None,
            },
            _ => self.extra_pak(port)?,
        };
        pak.beats_per_minute()
    }

    /// The Snap Station in controller `port + 1` (`port` 0–3), or `None`
    /// without one there.
    pub(crate) fn snap_station(&self, port: usize) -> Option<SnapStationStatus> {
        let pak = match port {
            0 => match &self.joybus {
                Joybus::Cartridge(cartridge) => cartridge.controller_pak.as_ref()?,
                Joybus::Diagnostic => return None,
            },
            _ => self.extra_pak(port)?,
        };
        pak.station().map(SnapStation::status)
    }

    pub(crate) fn extra_rumble_motor(&self, port: usize) -> Option<bool> {
        self.extra_pak(port)?.motor()
    }

    pub(crate) fn extra_controller_pak_contents(
        &self,
        port: usize,
    ) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.extra_pak(port)?.contents()
    }

    pub(crate) fn rumble_motor(&self) -> Option<bool> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge.controller_pak.as_ref()?.motor(),
            Joybus::Diagnostic => None,
        }
    }

    pub(crate) fn controller_pak_contents(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        match &self.joybus {
            Joybus::Cartridge(cartridge) => cartridge
                .controller_pak
                .as_ref()
                .and_then(ControllerPak::contents),
            Joybus::Diagnostic => None,
        }
    }

    pub(crate) fn register(address: PhysicalAddress) -> Option<u32> {
        (address.0 & 0xfff0_0000 == 0x0480_0000).then_some(address.0 & 0x1f)
    }

    /// RDRAM a pending PIF-to-RDRAM transfer will write.
    pub(crate) fn rdram_span(&self) -> Option<DmaSpan> {
        let start = self.pending.as_ref()?.rdram_destination?;
        Some((start as u32, PIF_BYTES as u64, Access::Write))
    }

    fn starts_pif_dma(register: u32, value: u32) -> bool {
        matches!(register, 0x04 | 0x10) && value & 0x7fc == PIF_RAM_ADDRESS & 0x7fc
    }

    // Accu64 #501–503 and #506 cover read contention. Extend the
    // active transfer's ownership to both strobes before reserving RAM.
    fn blocked_by_dma(&self, register: u32, value: u32, timed: bool) -> bool {
        timed
            && ((self.pending.is_some() && register == 0)
                || ((self.pending.is_some() || self.word_write_pending())
                    && Self::starts_pif_dma(register, value)))
    }

    /// RDRAM a write of `value` to `register` would transfer: an RDRAM-to-PIF
    /// write reads it at once, a PIF-to-RDRAM read writes it later.
    pub(crate) fn requested_span(&self, register: u32, value: u32, timed: bool) -> Option<DmaSpan> {
        if self.blocked_by_dma(register, value, timed) {
            return None;
        }
        let access = match register {
            0x04 => Access::Write,
            0x10 => Access::Read,
            _ => return None,
        };
        Some((self.dram, PIF_BYTES as u64, access))
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    pub(crate) fn encode_cartridge(&self, output: &mut Vec<u8>) {
        self.encode(output);
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            unreachable!("cartridge SI uses cartridge Joybus")
        };
        output.push(u8::from(cartridge.awaiting_boot_termination));
        output.extend(cartridge.written_words.to_be_bytes());
        output.push(u8::from(cartridge.layout.is_some()));
        if let Some(layout) = &cartridge.layout {
            for channel in layout {
                output.extend(match channel {
                    joybus::Channel::Skip => [0xff, 0xff],
                    joybus::Channel::LineReset => [0xff, 0xfe],
                    joybus::Channel::Packet(range) => [range.start as u8, range.end as u8],
                });
            }
        }
        output.push(u8::from(cartridge.word_write.is_some()));
        if let Some(write) = &cartridge.word_write {
            output.extend(write.due.ticks().to_be_bytes());
            if let Some((offset, bytes)) = write.ram {
                output.push(offset as u8);
                output.extend(bytes);
            } else {
                // Outside the RAM offset range and distinct from every WR4B to RAM.
                output.push(0xff);
                output.extend([0; 4]);
            }
        }
        output.push(u8::from(cartridge.eeprom.is_some()));
        if let Some(eeprom) = &cartridge.eeprom {
            eeprom.encode(output);
        }
        if let Some(clock) = &cartridge.clock {
            output.extend(b"JRTC\0");
            clock.encode(output);
        }
        output.push(u8::from(cartridge.controller_address_error));
        let memory = cartridge
            .controller_pak
            .as_ref()
            .filter(|pak| pak.contents().is_some());
        output.push(u8::from(memory.is_some()));
        if let Some(pak) = memory {
            pak.encode(output);
        }
        if cartridge.controller_origin != [0, 0] {
            output.extend(b"JORI\0");
            output.extend(cartridge.controller_origin.map(|axis| axis as u8));
        }
        if cartridge.controller_unplugged {
            output.extend(b"JOFF\0");
        }
        if let Some(pak) = cartridge
            .controller_pak
            .as_ref()
            .filter(|pak| pak.contents().is_none())
        {
            pak.encode(output);
        }
        for (port, controller) in cartridge.controllers.iter().enumerate() {
            let Some(controller) = controller else {
                continue;
            };
            output.extend(b"JPRT\0");
            output.push(port as u8 + 1);
            output.extend(controller.input.reply());
            output.extend(controller.origin.map(|axis| axis as u8));
            output.push(u8::from(controller.address_error));
        }
        if cartridge.dma_error {
            output.extend(b"SDME\0");
        }
        if cartridge.configure_refused {
            output.extend(b"JCFR\0");
        }
        if let Some(ready) = cartridge.joybus_ready {
            output.extend(b"JPRD\0");
            output.extend(ready.to_be_bytes());
        }
        if let Some(ready) = cartridge.direct_read_ready {
            output.extend(b"SR4B\0");
            output.extend(ready.to_be_bytes());
        }
        if let Some(hold) = cartridge.upload_hold {
            output.extend(b"SUPH\0");
            output.extend(hold.to_be_bytes());
        }
        if let Some(beat) = self
            .pending
            .as_ref()
            .and_then(|transfer| transfer.poll_beat)
        {
            output.extend(b"JPBT\0");
            output.push(beat);
        }
        if cartridge.x105_challenge {
            output.extend(b"JCHL\0");
        }
        for (port, pak) in cartridge.paks.iter().enumerate() {
            let Some(pak) = pak else {
                continue;
            };
            output.extend(b"JPAK\0");
            output.push(port as u8 + 1);
            pak.encode(output);
        }
        if let Some((port, voice)) = &cartridge.voice {
            output.extend(b"JVRU\0");
            output.push(*port as u8);
            voice.encode(output);
        }
        if let Some((port, mouse)) = &cartridge.mouse {
            output.extend(b"JMOU\0");
            output.push(*port as u8);
            mouse.encode(output);
        }
    }

    fn word_write_pending(&self) -> bool {
        matches!(&self.joybus, Joybus::Cartridge(cartridge) if cartridge.word_write.is_some())
    }

    fn bus_busy(&self) -> bool {
        self.pending.is_some() || self.word_write_pending()
    }

    pub(crate) fn read(&self, register: u32) -> Option<u32> {
        match register {
            0 => Some(self.dram),
            0x18 => {
                let direct = self.word_write_pending();
                let error = matches!(&self.joybus, Joybus::Cartridge(c) if c.dma_error);
                Some(
                    (u32::from(self.interrupt) << 12)
                        | (u32::from(error) << 3)
                        | (u32::from(direct) << 1)
                        | u32::from(direct || self.pending.is_some()),
                )
            }
            _ => None,
        }
    }

    pub(crate) fn is_pif_address(physical: PhysicalAddress) -> bool {
        physical.0 & 0xfff0_0000 == PIF_ROM_ADDRESS
    }

    fn pif_word_address(physical: PhysicalAddress) -> Option<u32> {
        if !Self::is_pif_address(physical) || !physical.0.is_multiple_of(4) {
            return None;
        }
        Some(PIF_ROM_ADDRESS | (physical.0 & 0x7ff))
    }

    /// The word and any additional CPU wait for the serial bus.
    pub(crate) fn read_pif_word(
        &self,
        physical: PhysicalAddress,
        time: GuestTime,
        timed: bool,
    ) -> Option<(u32, u32)> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        let offset = Self::pif_word_address(physical)?.checked_sub(PIF_RAM_ADDRESS)? as usize;
        // A transfer and the post-write hold run concurrently.
        let ready = cartridge.direct_read_ready.filter(|_| timed).unwrap_or(0);
        let wait_until = |end: u64| u32::try_from(end.max(ready).checked_sub(time.ticks())?).ok();
        let mut word_wait = wait_until(time.ticks())?;
        if let Some(write) = &cartridge.word_write {
            // Forward the eventual result without committing early. In the
            // diagnostic profile WR4B finishes on this instruction's tick.
            if timed {
                word_wait = wait_until(write.due.ticks())?;
            } else if write.due > time.checked_next()? {
                return None;
            }
            if let Some((written_offset, mut bytes)) = write.ram
                && offset == written_offset
            {
                if offset == PIF_BYTES - 4 {
                    bytes[3] = cartridge.completed_command(bytes[3]);
                }
                return Some((u32::from_be_bytes(bytes), word_wait));
            }
        }
        if let Some(upload) = self.pending.as_ref().filter(|dma| dma.timed_upload) {
            // RD4B follows the upload, even if this word was never written
            // before. Wait for the latched bytes without parsing twice.
            let mut bytes: [u8; 4] = upload.bytes[offset..offset + 4]
                .try_into()
                .expect("aligned PIF RAM word");
            if offset == PIF_BYTES - 4 {
                bytes[3] = cartridge.completed_command(bytes[3]);
            }
            return Some((u32::from_be_bytes(bytes), wait_until(upload.due.ticks())?));
        }
        // The PIF zeroes its RAM at power-on and boot uses it from the CIC
        // seeds at 0x24 on. What boot leaves there isn't settled.
        if offset >= 0x24 && cartridge.written_words & (1 << (offset / 4)) == 0 {
            return None;
        }
        let (frame, wait) = if let Some(transfer) = &self.pending {
            // A timed RD64B owns the serial bus through the last beat.
            // The PIF has already sampled the reply for that transfer.
            // Forward it to this load without advancing the DMA or its IRQ.
            if !timed || transfer.rdram_destination.is_none() {
                return None;
            }
            // Atomic replies already name the completion deadline.
            // EEPROM programming has its own, later completion.
            let remaining = transfer
                .poll_beat
                .map_or(0, |next| LAST_BEAT - usize::from(next));
            let end = transfer.due.ticks() + remaining as u64 * POLL_BEAT_TICKS;
            (&transfer.bytes, wait_until(end)?)
        } else {
            (self.pif.as_ref()?, word_wait)
        };
        let word = frame[offset..offset + 4]
            .try_into()
            .expect("aligned PIF RAM word");
        Some((u32::from_be_bytes(word), wait))
    }

    pub(crate) fn write_pif_word(
        &mut self,
        physical: PhysicalAddress,
        value: u32,
        time: GuestTime,
        timed: bool,
    ) -> bool {
        let (Some(address), Joybus::Cartridge(cartridge)) =
            (Self::pif_word_address(physical), &mut self.joybus)
        else {
            return false;
        };
        if cartridge.word_write.is_some() {
            return true;
        }
        if self.pending.is_some() {
            return false;
        }
        // Nominal 1,100 Count for a posted PIF RAM store. Locked ROM
        // and direct-load diagnostics keep the short interval.
        let ticks = if timed && address >= PIF_RAM_ADDRESS {
            2_200
        } else {
            2
        };
        let Some(due) = time.ticks().checked_add(ticks).map(GuestTime::from_ticks) else {
            return false;
        };
        let bytes = value.to_be_bytes();
        let offset = address
            .checked_sub(PIF_RAM_ADDRESS)
            .map(|offset| offset as usize);
        if offset == Some(PIF_BYTES - 4) {
            let offset = PIF_BYTES - 4;
            if !cartridge.supports_control(bytes[3]) {
                return false;
            }
            if bytes[3] & CONFIGURE_JOYBUS != 0 {
                if cartridge.written_words | (1 << (offset / 4)) != u16::MAX {
                    return false;
                }
                let mut frame = self.pif.expect("initialized PIF RAM");
                frame[offset..].copy_from_slice(&bytes);
                if cartridge.packet_layout(&frame).is_none() {
                    return false;
                }
            }
        }
        if timed && offset.is_some() {
            // In Accu64 the extra LW wait persists at +1792 Count and
            // is gone by +2048. Only an accepted RAM store renews it.
            let Some(ready) = time.ticks().checked_add(4096) else {
                return false;
            };
            // WR4B is refused while an upload is busy, so this hold always
            // outlasts an upload's.
            debug_assert!(cartridge.direct_read_ready.is_none_or(|held| held <= ready));
            cartridge.direct_read_ready = Some(ready);
        }
        cartridge.word_write = Some(WordWrite {
            due,
            ram: offset.map(|offset| (offset, bytes)),
        });
        true
    }

    pub(crate) fn write(
        &mut self,
        register: u32,
        value: u32,
        time: GuestTime,
        ram: &[u8],
        layout: RdramMap,
        timed: bool,
    ) -> bool {
        self.write_observed(
            (register, value),
            time,
            ram,
            layout,
            timed,
            &mut Default::default(),
        )
    }

    pub(crate) fn write_observed(
        &mut self,
        (register, value): (u32, u32),
        time: GuestTime,
        ram: &[u8],
        layout: RdramMap,
        timed: bool,
        activity: &mut crate::EepromActivity,
    ) -> bool {
        if self.blocked_by_dma(register, value, timed)
            && let Joybus::Cartridge(cartridge) = &mut self.joybus
        {
            cartridge.dma_error = true;
            return true;
        }
        if !timed && register != 0x18 && self.word_write_pending() {
            return false;
        }
        match register {
            0 if self.pending.is_none() => self.dram = value & 0x00ff_ffff,
            _ if Self::starts_pif_dma(register, value) => {
                let start = self.dram as usize;
                if self.pending.is_some()
                    || !start.is_multiple_of(RDRAM_BEAT_BYTES)
                    || !layout.covers(self.dram, self.dram + PIF_BYTES as u32)
                {
                    return false;
                }
                self.pending = if register == 0x10 {
                    // A timed upload starts once the PIF has finished with
                    // the previous one, clears busy and raises MI.SI after
                    // its transfer, and holds the PIF until a later point.
                    let (begin, irq, hold) = if timed {
                        let held = match &self.joybus {
                            Joybus::Cartridge(cartridge) => cartridge.upload_hold,
                            Joybus::Diagnostic => None,
                        };
                        (
                            time.ticks().max(held.unwrap_or(0)),
                            UPLOAD_IRQ_TICKS,
                            UPLOAD_HOLD_TICKS,
                        )
                    } else {
                        (time.ticks(), 2, 2)
                    };
                    let (Some(due), Some(hold)) = (begin.checked_add(irq), begin.checked_add(hold))
                    else {
                        return false;
                    };
                    let due = GuestTime::from_ticks(due);
                    let mut bytes = [0; PIF_BYTES];
                    let (beats, _) = bytes.as_chunks_mut::<RDRAM_BEAT_BYTES>();
                    for (index, beat) in beats.iter_mut().enumerate() {
                        let address = PhysicalAddress((start + index * RDRAM_BEAT_BYTES) as u32);
                        let range = layout
                            .range(address, RDRAM_BEAT_BYTES)
                            .expect("covered SI source beat");
                        layout.copy_read(ram, range, beat);
                    }
                    let command = bytes[PIF_BYTES - 1];
                    let supported = match &mut self.joybus {
                        Joybus::Diagnostic => {
                            command == CONFIGURE_JOYBUS
                                && bytes[..3] == [1, 4, 1]
                                && bytes[7] == 0xfe
                        }
                        // Preparation counts from the IRQ, as the captures
                        // that fit it measure from raw MI.SI.
                        Joybus::Cartridge(cartridge) => cartridge.begin_upload(&bytes, due, timed),
                    };
                    if !supported {
                        return false;
                    }
                    if timed && let Joybus::Cartridge(cartridge) = &mut self.joybus {
                        // An earlier WR4B was accepted no later than this
                        // store, so this hold outlasts its hold.
                        cartridge.direct_read_ready = Some(hold);
                        cartridge.upload_hold = Some(hold);
                    }
                    Some(Transfer {
                        due,
                        bytes,
                        rdram_destination: None,
                        timed_upload: timed,
                        poll_beat: None,
                    })
                } else {
                    let Some(reply) = self.exchange(start, time, timed, activity) else {
                        return false;
                    };
                    if let Joybus::Cartridge(cartridge) = &mut self.joybus {
                        cartridge.joybus_ready = None;
                    }
                    Some(reply)
                };
            }
            0x18 => self.interrupt = false,
            _ => return false,
        }
        true
    }

    /// Whether `advance` at `time` would change any state. Skipping it
    /// otherwise is exact.
    pub(crate) fn due(&self, time: GuestTime) -> bool {
        if let Joybus::Cartridge(cartridge) = &self.joybus
            && (cartridge
                .direct_read_ready
                .is_some_and(|end| end <= time.ticks())
                || cartridge.upload_hold.is_some_and(|end| end <= time.ticks())
                || cartridge
                    .joybus_ready
                    .is_some_and(|end| end <= time.ticks())
                || cartridge
                    .eeprom
                    .as_ref()
                    .is_some_and(|eeprom| eeprom.due(time))
                || cartridge
                    .word_write
                    .as_ref()
                    .is_some_and(|write| write.due <= time))
        {
            return true;
        }
        self.pending
            .as_ref()
            .is_some_and(|transfer| transfer.due <= time)
    }

    /// The earliest tick at which [`Self::due`] becomes true while no
    /// register access intervenes, if any.
    pub(crate) fn next_due(&self) -> Option<u64> {
        let mut next = self.pending.as_ref().map(|transfer| transfer.due.ticks());
        if let Joybus::Cartridge(cartridge) = &self.joybus {
            for due in [
                cartridge.joybus_ready,
                cartridge.direct_read_ready,
                cartridge.upload_hold,
                cartridge.eeprom.as_ref().and_then(Eeprom::next_due),
                cartridge.word_write.as_ref().map(|write| write.due.ticks()),
            ]
            .into_iter()
            .flatten()
            {
                next = Some(next.map_or(due, |next| next.min(due)));
            }
        }
        next
    }

    pub(crate) fn advance(
        &mut self,
        time: GuestTime,
        ram: &mut [u8],
        mut hidden: Option<&mut crate::hidden_rdram::HiddenRdram>,
        layout: RdramMap,
    ) {
        // Advancing is a no-op unless due. `advance_tick` also checks `due` first
        // to avoid the RDRAM decode, so this is the one guard for both.
        if !self.due(time) {
            return;
        }
        if let Joybus::Cartridge(cartridge) = &mut self.joybus {
            cartridge
                .direct_read_ready
                .take_if(|end| *end <= time.ticks());
            cartridge.upload_hold.take_if(|end| *end <= time.ticks());
            cartridge.joybus_ready.take_if(|end| *end <= time.ticks());
            if let Some(eeprom) = &mut cartridge.eeprom {
                eeprom.advance(time);
            }
            if let Some(write) = cartridge.word_write.take_if(|write| write.due <= time) {
                if let Some((offset, bytes)) = write.ram {
                    let frame = self.pif.get_or_insert([0; PIF_BYTES]);
                    frame[offset..offset + 4].copy_from_slice(&bytes);
                    cartridge.joybus_ready = None;
                    cartridge.written_words |= 1 << (offset / 4);
                    if offset == PIF_BYTES - 4 {
                        cartridge.apply_control(frame);
                    }
                }
                self.interrupt = true;
            }
        }
        if let Some(mut transfer) = self.pending.take_if(|transfer| transfer.due <= time) {
            if let Some(start) = transfer.rdram_destination {
                let (beats, _) = transfer.bytes.as_chunks::<RDRAM_BEAT_BYTES>();
                let first = usize::from(transfer.poll_beat.unwrap_or(0));
                for (index, beat) in beats.iter().enumerate().skip(first) {
                    let address = PhysicalAddress((start + index * RDRAM_BEAT_BYTES) as u32);
                    if let Some(range) = layout.range(address, RDRAM_BEAT_BYTES) {
                        ram[range.clone()].copy_from_slice(beat);
                        crate::hidden_rdram::transfer(hidden.as_deref_mut(), ram, range);
                    }
                    if transfer.poll_beat.is_none() || index == LAST_BEAT {
                        continue;
                    }
                    // Issue checked the final deadline. Drain elapsed beats
                    // before returning the next event to the scheduler.
                    transfer.due = GuestTime::from_ticks(transfer.due.ticks() + POLL_BEAT_TICKS);
                    if transfer.due > time {
                        transfer.poll_beat = Some((index + 1) as u8);
                        self.dram = (start + (index + 1) * RDRAM_BEAT_BYTES) as u32;
                        self.pending = Some(transfer);
                        return;
                    }
                }
                let retained = if transfer.poll_beat.is_some() {
                    RDRAM_BEAT_BYTES
                } else {
                    4
                };
                self.dram = (start + PIF_BYTES - retained) as u32;
            } else {
                if transfer.timed_upload {
                    // WR64B holds SI_DRAM_ADDR against writes while busy.
                    // Accu64 #545/#546 see the final eight-byte burst at IRQ.
                    self.dram += (PIF_BYTES - RDRAM_BEAT_BYTES) as u32;
                }
                if let Joybus::Cartridge(cartridge) = &mut self.joybus {
                    cartridge.written_words = u16::MAX;
                    cartridge.apply_control(&mut transfer.bytes);
                } else {
                    transfer.bytes[PIF_BYTES - 1] = 0;
                }
            }
            self.pif = Some(transfer.bytes);
            self.interrupt = true;
        }
    }

    /// Set port 1's input: connect its controller on a cartridge, or set
    /// the diagnostic's. Returns `false`, changing nothing, while the
    /// mouse holds port 1.
    pub(super) fn set_controller(&mut self, state: ControllerState) -> bool {
        match self.joybus {
            Joybus::Cartridge(_) => self.set_cartridge_controller(0, Some(state)),
            Joybus::Diagnostic => {
                self.controller = state;
                true
            }
        }
    }

    pub(super) fn last_poll(&self, port: usize) -> Option<(GuestTime, &[u8])> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        Some(cartridge.last_polls.get(port)?.as_ref()?.observed())
    }

    /// Keep the historical reply, but never transfer the caller's active
    /// observation to a new machine through an in-memory checkpoint.
    pub(crate) fn snapshot(&self) -> Self {
        let mut state = self.clone();
        if let Joybus::Cartridge(cartridge) = &mut state.joybus {
            cartridge.poll_window = None;
        }
        state
    }

    pub(super) fn begin_poll_window(&mut self) {
        if let Joybus::Cartridge(cartridge) = &mut self.joybus {
            cartridge
                .poll_window
                .get_or_insert_with(Default::default)
                .fill(None);
        }
    }

    pub(super) fn polls(&self, port: usize) -> Option<ControllerPolls<'_>> {
        let Joybus::Cartridge(cartridge) = &self.joybus else {
            return None;
        };
        let start = cartridge.poll_window.as_ref()?.get(port)?.as_ref()?;
        Some(ControllerPolls {
            count: start.count,
            first: start.first.observed(),
            last: self.last_poll(port)?,
        })
    }

    pub(super) fn last_sample(&self) -> Option<GuestTime> {
        self.sampled_at
    }

    fn exchange(
        &mut self,
        destination: usize,
        time: GuestTime,
        timed: bool,
        activity: &mut crate::EepromActivity,
    ) -> Option<Transfer> {
        let deadline = |ticks| time.ticks().checked_add(ticks).map(GuestTime::from_ticks);
        let mut transfer = Transfer {
            due: deadline(2)?,
            bytes: self.pif?,
            rdram_destination: Some(destination),
            timed_upload: false,
            poll_beat: None,
        };
        let frame = &mut transfer.bytes;
        let Joybus::Cartridge(cartridge) = &mut self.joybus else {
            frame[3..7].copy_from_slice(&self.controller.reply());
            self.sampled_at = Some(time);
            return Some(transfer);
        };

        // SM5 PIF firmware: a 64-byte read with the challenge bit runs the
        // CIC exchange instead of Joybus once boot has terminated. Before
        // that, the read returns PIF RAM unchanged.
        if frame[PIF_BYTES - 1] & CIC_CHALLENGE != 0 {
            // Earlier PIF RAM words hold OSInfo and checksum bytes that
            // the cold profile does not model, as for a Joybus read.
            if !cartridge.x105_challenge || cartridge.written_words != u16::MAX {
                return None;
            }
            if !cartridge.awaiting_boot_termination {
                frame[PIF_BYTES - 1] &= !CIC_CHALLENGE;
                let challenge = (&mut frame[cic::CHALLENGE])
                    .try_into()
                    .expect("15 challenge bytes");
                cic::x105_respond(challenge);
            }
            return Some(transfer);
        }

        if cartridge.configure_refused {
            return None;
        }
        let Some(layout) = &cartridge.layout else {
            return (cartridge.written_words == u16::MAX).then_some(transfer);
        };

        // A write without the configure bit may have edited the bytes since
        // they were parsed. The PIF reads the lengths again at the offsets
        // it prepared.
        let layout = joybus::prepared_packets(
            frame,
            layout,
            cartridge.ports(),
            cartridge.cartridge_devices(),
        )?;
        let start = time.ticks().max(cartridge.joybus_ready.unwrap_or_default());
        if timed
            && cartridge.eeprom.is_some()
            && let Some(timing) = joybus::eeprom_timing(frame, &layout)
        {
            transfer.due = GuestTime::from_ticks(start.checked_add(timing.service)?);
        } else if timed
            && let Some(poll) = joybus::poll(frame, &layout)
            && let Some(ticks) = joybus::poll_ticks(poll, cartridge.connected())
        {
            let end = start.checked_add(ticks)?;
            transfer.due = GuestTime::from_ticks(end - LAST_BEAT as u64 * POLL_BEAT_TICKS);
            transfer.poll_beat = Some(0);
        } else if timed
            && let Some(ticks) = joybus::pak_ticks(frame, &layout, cartridge.pak_ports())
                .or_else(|| joybus::voice_ticks(frame, &layout, cartridge.ports()))
        {
            transfer.due = GuestTime::from_ticks(start.checked_add(ticks)?);
        }
        // A controller counts the stick's pulses since Reset in one byte per
        // axis, up and down, and sends the count. So it goes around at the
        // end of the byte. This is inferred from Nintendo's patents, not
        // measured.
        let mut replies = [[0; 4]; joybus::PORTS];
        for (port, reply) in replies.iter_mut().enumerate() {
            let (input, origin) = match port {
                0 if cartridge.controller_unplugged => continue,
                0 => (self.controller, cartridge.controller_origin),
                _ => match &cartridge.controllers[port - 1] {
                    Some(controller) => (controller.input, controller.origin),
                    None => continue,
                },
            };
            *reply = input.reply();
            for (count, origin) in reply[2..].iter_mut().zip(origin) {
                *count = count.wrapping_sub(origin as u8);
            }
        }
        // A refusal comes before any device effect: only the cartridge
        // channel (4) can refuse (EEPROM or clock), and it runs first.
        for (channel, prepared) in layout.iter().cloned().enumerate().rev() {
            // A line reset has no packet data or receive buffer. The
            // reference models the PIF frame, leaving wire effects uncovered.
            let joybus::Channel::Packet(window) = prepared else {
                continue;
            };
            let packet = &mut frame[window];
            packet[1] &= 0x3f;
            if packet[1] == 0 {
                // Admitted send-only commands have no device effects.
                // The SM5 clears the flags even for a live 00 00 header,
                // then skips the receive loop and its error check.
                continue;
            }
            let poll = match channel {
                0..joybus::PORTS
                    if let Some((_, mouse)) = cartridge
                        .mouse
                        .as_mut()
                        .filter(|(port, _)| *port == channel) =>
                {
                    mouse.exchange(packet, time)
                }
                0 => {
                    if cartridge.controller_unplugged {
                        packet[1] |= 0x80;
                        continue;
                    }
                    let port = Port {
                        time,
                        input: self.controller,
                        origin: &mut cartridge.controller_origin,
                        address_error: &mut cartridge.controller_address_error,
                        pak: cartridge.controller_pak.as_mut(),
                    };
                    port.exchange(packet, &replies[0])
                }
                1..joybus::PORTS
                    if let Some((_, voice)) = cartridge
                        .voice
                        .as_mut()
                        .filter(|(port, _)| *port == channel) =>
                {
                    voice.exchange(packet);
                    None
                }
                1..joybus::PORTS => {
                    let Some(controller) = &mut cartridge.controllers[channel - 1] else {
                        packet[1] |= 0x80;
                        continue;
                    };
                    let port = Port {
                        time,
                        input: controller.input,
                        origin: &mut controller.origin,
                        address_error: &mut controller.address_error,
                        pak: cartridge.paks[channel - 1].as_mut(),
                    };
                    port.exchange(packet, &replies[channel])
                }
                joybus::EEPROM_CHANNEL => {
                    if let Some(clock) = &mut cartridge.clock
                        && joybus::clock_command(packet[0], packet[1], packet[2])
                    {
                        if !clock.exchange(packet, time) {
                            return None;
                        }
                    } else if let Some(eeprom) = &mut cartridge.eeprom {
                        // A controller poll with separate beats cannot include
                        // an EEPROM packet. This is the whole reply deadline.
                        if !eeprom.exchange(packet, time, transfer.due, activity) {
                            return None;
                        }
                    } else {
                        packet[1] |= 0x80;
                    }
                    None
                }
                _ => {
                    packet[1] |= 0x80;
                    None
                }
            };
            if let Some(poll) = poll {
                self.sampled_at = Some(time);
                cartridge.last_polls[channel] = Some(poll);
                if let Some(window) = &mut cartridge.poll_window {
                    let start = window[channel].get_or_insert(PollStart {
                        first: poll,
                        count: 0,
                    });
                    start.count += 1;
                }
            }
        }
        Some(transfer)
    }
}

impl Si {
    pub(super) const MAX_ENCODED: usize = 4 + 1 + 4 + 1 + 8 + 1 + PIF_BYTES + 1 + 8 + PIF_BYTES + 4;

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.dram.to_be_bytes());
        output.push(u8::from(self.interrupt));
        output.extend(self.controller.buttons.to_be_bytes());
        output.extend([self.controller.x as u8, self.controller.y as u8]);
        output.push(u8::from(self.sampled_at.is_some()));
        if let Some(time) = self.sampled_at {
            output.extend(time.ticks().to_be_bytes());
        }
        output.push(u8::from(self.pif.is_some()));
        if let Some(pif) = self.pif {
            output.extend(pif);
        }
        match &self.pending {
            None => output.push(0),
            Some(transfer) => {
                output.push(if transfer.timed_upload {
                    3 // Cartridge fingerprint only. M1 never issues timed uploads.
                } else if transfer.rdram_destination.is_some() {
                    2
                } else {
                    1
                });
                output.extend(transfer.due.ticks().to_be_bytes());
                output.extend(transfer.bytes);
                if let Some(address) = transfer.rdram_destination {
                    output.extend((address as u32).to_be_bytes());
                }
            }
        }
    }

    pub(super) fn decode(reader: &mut super::codec::Reader<'_>, time: GuestTime) -> Option<Self> {
        let dram = reader.u32()?;
        if dram > 0xff_ffff {
            return None;
        }
        let interrupt = reader.flag()?;
        let controller = ControllerState {
            buttons: reader.u16()?,
            x: reader.byte()? as i8,
            y: reader.byte()? as i8,
        };
        let sampled_at = if reader.flag()? {
            let sample = GuestTime::from_ticks(reader.u64()?);
            if sample >= time {
                return None;
            }
            Some(sample)
        } else {
            None
        };
        let pif = if reader.flag()? {
            let bytes: [u8; PIF_BYTES] = reader.bytes()?;
            if bytes[..3] != [1, 4, 1] || bytes[7] != 0xfe || bytes[63] != 0 {
                return None;
            }
            Some(bytes)
        } else {
            None
        };
        let tag = reader.byte()?;
        let pending = match tag {
            0 => None,
            1 | 2 => {
                let due = GuestTime::from_ticks(reader.u64()?);
                let bytes: [u8; PIF_BYTES] = reader.bytes()?;
                if Some(due) != time.checked_next()
                    || bytes[..3] != [1, 4, 1]
                    || bytes[7] != 0xfe
                    || bytes[63] != u8::from(tag == 1)
                {
                    return None;
                }
                let start = dram as usize;
                if !start.is_multiple_of(8) || start > crate::Machine::BASE_RDRAM_BYTES - PIF_BYTES
                {
                    return None;
                }
                let rdram_destination = if tag == 2 {
                    let address = reader.u32()? as usize;
                    let mut configured = pif?;
                    configured[3..7].copy_from_slice(&bytes[3..7]);
                    if address != start
                        || sampled_at.and_then(GuestTime::checked_next) != Some(time)
                        || configured != bytes
                    {
                        return None;
                    }
                    Some(address)
                } else {
                    None
                };
                Some(Transfer {
                    due,
                    bytes,
                    rdram_destination,
                    timed_upload: false,
                    poll_beat: None,
                })
            }
            _ => return None,
        };
        Some(Self {
            dram,
            pif,
            pending,
            interrupt,
            controller,
            sampled_at,
            joybus: Joybus::Diagnostic,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{CONTROLLER_PAK_BYTES, ControllerState, GuestTime, RdramMap, Si, UPLOAD_IRQ_TICKS};
    use crate::m1::codec::Reader;

    #[test]
    fn timed_word_store_owns_si_but_leaves_the_dram_address_available() {
        use super::PIF_RAM_ADDRESS;
        use crate::PhysicalAddress;
        let at = GuestTime::from_ticks;
        let mut ram = [0x55; 128];
        let layout = RdramMap::Linear(ram.len());
        let mut si = Si::cartridge(None);
        let first = PhysicalAddress(PIF_RAM_ADDRESS);
        let second = PhysicalAddress(PIF_RAM_ADDRESS + 4);
        assert!(si.write_pif_word(first, 0x1234, at(0), true));
        si.advance(at(2200), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(2201), &ram, layout, true));
        assert!(si.write_pif_word(second, 0x5678, at(2300), true));
        assert!(si.write(0, 64, at(2400), &ram, layout, true));
        assert_eq!(si.read(0), Some(64));
        assert_eq!(si.read(0x18), Some(3));
        assert_eq!(
            si.read_pif_word(first, at(2500), true),
            Some((0x1234, 3896))
        );
        assert_eq!(
            si.read_pif_word(second, at(2500), true),
            Some((0x5678, 3896))
        );
        for register in [4, 0x10] {
            let mut overlap = si.clone();
            assert_eq!(overlap.requested_span(register, 0x7c0, true), None);
            assert!(overlap.write(register, 0x7c0, at(2600), &ram, layout, true));
            assert_eq!(overlap.next_due(), Some(4500));
            overlap.advance(at(4499), &mut ram, None, layout);
            assert_eq!(overlap.read(0x18), Some(0x0b));
            assert_eq!(&overlap.pif.unwrap()[4..8], &[0; 4]);
            overlap.advance(at(4500), &mut ram, None, layout);
            assert_eq!(overlap.read(0x18), Some(0x1008));
            assert_eq!(&overlap.pif.unwrap()[4..8], &[0, 0, 0x56, 0x78]);
            // The data port remains occupied after SI becomes idle.
            assert_eq!(overlap.next_due(), Some(6396));
            assert_eq!(ram, [0x55; 128]);
        }
    }

    #[test]
    fn direct_read_delay_outlasts_the_posted_write_and_ack() {
        let at = GuestTime::from_ticks;
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let mut si = Si::cartridge(None);
        let word = crate::PhysicalAddress(super::PIF_RAM_ADDRESS);
        assert!(si.write_pif_word(word, 0x1357, at(0), true));
        assert!(si.write_pif_word(word, 0x2468, at(100), true)); // ignored
        si.advance(at(2200), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(0x1000));
        assert!(si.write(0x18, 0, at(2210), &ram, layout, true));
        // Accu64's +1792 Count opening issues at +1795..1797. The
        // observed active LW cost 1222..1340 Count, settled about 1000.
        let mut held = Vec::new();
        si.encode_cartridge(&mut held);
        assert_eq!(si.read_pif_word(word, at(3592), true), Some((0x1357, 504)));
        assert!(!si.due(at(4095)));
        assert_eq!(si.read_pif_word(word, at(4095), true), Some((0x1357, 1)));
        assert!(si.due(at(4096)));
        si.advance(at(4096), &mut ram, None, layout);
        assert_eq!(si.read_pif_word(word, at(4096), true), Some((0x1357, 0)));
        assert_eq!(si.read(0x18), Some(0));
        assert_eq!(si.next_due(), None);
        let mut settled = Vec::new();
        si.encode_cartridge(&mut settled);
        assert_ne!(held, settled);
    }

    #[test]
    fn timed_upload_publishes_the_latched_frame_and_interrupt_on_busy_clear() {
        let mut si = Si::cartridge(None);
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        // Prime an acknowledged frame so the read can fail only on busy.
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
        si.advance(at(6320), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(6321), &ram, layout, true));
        assert!(si.clone().write(4, 0x7c0, at(6322), &ram, layout, true));

        assert!(si.write(0, 0, at(6322), &ram, layout, true));
        ram[0] = 0x42;
        assert!(si.write(0x10, 0x7c0, at(6322), &ram, layout, true));
        ram[0] = 0x99;
        // The previous upload's hold ended at 6,320, so this one starts at
        // its store and clears busy 4,700 ticks later.
        assert_eq!(si.next_due(), Some(11022));
        si.advance(at(11021), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(1));
        assert_eq!(si.pif.unwrap()[0], 0);
        assert_eq!(si.read(0), Some(0));
        // Unsupported PIF targets still fail without latching an error.
        assert!(!si.write(0x10, 0x1fc0_0000, at(11021), &ram, layout, true));
        assert_eq!(si.read(0x18), Some(1));
        // Neither strobe on the last busy tick can sample RAM again.
        for register in [4, 0x10] {
            let mut overlap = si.clone();
            assert!(overlap.requested_span(register, 0x7c0, true).is_none());
            assert!(overlap.write(register, 0x7c0, at(11021), &ram, layout, true));
            assert_eq!(overlap.read(0x18), Some(9));
            overlap.advance(at(11022), &mut ram, None, layout);
            assert_eq!(overlap.read(0x18), Some(0x1008));
            assert_eq!(overlap.pif.unwrap()[0], 0x42);
            assert_eq!(overlap.read(0), Some(56));
            // The hold still ends 6,320 ticks after the upload's start.
            assert_eq!(overlap.next_due(), Some(12642));
        }
        let mut restored = si.clone();
        for pending in [&mut si, &mut restored] {
            pending.advance(at(11022), &mut ram, None, layout);
            assert_eq!(pending.read(0x18), Some(0x1000));
            assert_eq!(pending.pif.unwrap()[0], 0x42);
            assert_eq!(pending.read(0), Some(56));
            assert_eq!(pending.next_due(), Some(12642));
            assert!(pending.write(0x18, 0, at(11023), &ram, layout, true));
            pending.advance(at(11024), &mut ram, None, layout);
            assert_eq!(pending.read(0x18), Some(0));
            assert!(pending.write(4, 0x7c0, at(11024), &ram, layout, true));
        }
    }

    #[test]
    fn a_timed_upload_raises_its_irq_before_the_pif_hold_and_the_next_one_waits() {
        use crate::PhysicalAddress;
        // Accu64 1feb217 si.md: WR64B issue to raw MI.SI 2,317..2,410 Count
        // where its captures intersect, and a fresh LW issued after ACK
        // returns 4,121..4,248 Count after the offer.
        assert!((2_317..=2_410).contains(&(super::UPLOAD_IRQ_TICKS / 2)));
        let mut si = Si::cartridge(None);
        let mut ram = [0; 128];
        ram[4..8].copy_from_slice(&0x2468_ace0_u32.to_be_bytes());
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        assert!(si.write(0x10, 0x7c0, at(100), &ram, layout, true));
        assert_eq!(si.next_due(), Some(4800));
        si.advance(at(4799), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(1));
        si.advance(at(4800), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(0x1000));
        assert_eq!(si.next_due(), Some(6420));
        // ACK about 20 Count after the IRQ, then the LW 22..25 Count later.
        assert!(si.write(0x18, 0, at(4840), &ram, layout, true));
        let word = PhysicalAddress(super::PIF_RAM_ADDRESS + 4);
        let issue = 4_888;
        let (value, wait) = si.read_pif_word(word, at(issue), true).unwrap();
        assert_eq!(value, 0x2468_ace0);
        let load = u64::from(crate::cpu_stall::PIF_RAM_LOAD) + 1;
        let returned = issue + u64::from(wait) + load - 100;
        assert!((4_121..=4_248).contains(&(returned / 2)), "{returned}");
        // Issued during the hold, the next upload starts when it ends.
        // n64-systembench issues each later upload about 120..300 ticks
        // after the busy clear and averages 6,098 ticks to the next one.
        let busy = |gap: u64| {
            let mut next = si.clone();
            assert!(next.write(0x10, 0x7c0, at(4800 + gap), &ram, layout, true));
            next.next_due().unwrap() - (4800 + gap)
        };
        assert!(busy(300) <= 6_098 && 6_098 <= busy(120));
        assert!(si.write(0x10, 0x7c0, at(4820), &ram, layout, true));
        assert_eq!(si.read(0x18), Some(1));
        assert_eq!(si.next_due(), Some(6420 + 4700));
        si.advance(at(11119), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(1));
        si.advance(at(11120), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(0x1000));
        assert_eq!(si.next_due(), Some(6420 + 6320));
        // An untimed upload keeps its two-tick diagnostic transfer.
        let mut untimed = Si::cartridge(None);
        assert!(untimed.write(0x10, 0x7c0, at(0), &ram, layout, false));
        assert_eq!(untimed.next_due(), Some(2));
    }

    #[test]
    fn a_wr4b_during_the_upload_hold_leaves_the_upload_hold_alone() {
        let mut si = Si::cartridge(None);
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        let encode = |si: &Si| {
            let mut bytes = Vec::new();
            si.encode_cartridge(&mut bytes);
            bytes
        };
        let has = |bytes: &[u8], tag: &[u8]| bytes.windows(tag.len()).any(|w| w == tag);
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
        si.advance(at(4700), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(4701), &ram, layout, true));
        let word = crate::PhysicalAddress(super::PIF_RAM_ADDRESS + 4);
        assert!(si.write_pif_word(word, 0x1357, at(4800), true));
        assert_eq!(si.next_due(), Some(6320));
        assert!(has(&encode(&si), b"SUPH\0"));
        si.advance(at(6320), &mut ram, None, layout);
        let super::Joybus::Cartridge(cartridge) = &si.joybus else {
            unreachable!()
        };
        assert_eq!(cartridge.upload_hold, None);
        assert_eq!(cartridge.direct_read_ready, Some(4800 + 4096));
        let held = encode(&si);
        assert!(has(&held, b"SR4B\0") && !has(&held, b"SUPH\0"));
        si.advance(at(7000), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(7001), &ram, layout, true));
        assert!(si.write(0x10, 0x7c0, at(7100), &ram, layout, true));
        assert_eq!(si.next_due(), Some(7100 + 4700));
    }

    #[test]
    fn a_wr4b_hold_delays_reads_but_not_a_following_upload() {
        let mut si = Si::cartridge(None);
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        // Prime PIF RAM so the word store is accepted.
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
        si.advance(at(6320), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(6321), &ram, layout, true));
        let word = crate::PhysicalAddress(super::PIF_RAM_ADDRESS + 4);
        assert!(si.write_pif_word(word, 0x1357, at(6400), true));
        si.advance(at(6400 + 2_200), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(8601), &ram, layout, true));
        // The read hold lasts to 6,400 + 4,096; the upload starts at once.
        assert!(si.write(0x10, 0x7c0, at(8700), &ram, layout, true));
        assert_eq!(si.next_due(), Some(8700 + 4700));
        let super::Joybus::Cartridge(cartridge) = &si.joybus else {
            unreachable!()
        };
        assert_eq!(cartridge.upload_hold, Some(8700 + 6320));
        assert_eq!(cartridge.direct_read_ready, Some(8700 + 6320));
    }

    #[test]
    fn timed_upload_rejects_retarget_and_read_without_sampling_the_controller() {
        use crate::PhysicalAddress;
        let mut si = Si::cartridge(None);
        let mut ram = [0xa5; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        ram[..64].fill(0);
        ram[..9].copy_from_slice(&[0xff, 1, 4, 1, 0x12, 0x34, 0x56, 0x78, 0xfe]);
        ram[63] = 1;
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
        assert!(si.write(0, 64, at(50), &ram, layout, true));
        assert_eq!(si.read(0), Some(0));
        assert_eq!(si.read(0x18), Some(9));
        assert_eq!(si.requested_span(4, 0x7c0, true), None);
        assert!(si.write(4, 0x7c0, at(100), &ram, layout, true));
        let word = PhysicalAddress(super::PIF_RAM_ADDRESS + 4);
        assert_eq!(
            si.read_pif_word(word, at(150), true),
            Some((0x1234_5678, 6170))
        );
        let control = PhysicalAddress(super::PIF_RAM_ADDRESS + 60);
        assert_eq!(si.read_pif_word(control, at(4699), true), Some((0, 1621)));
        assert_eq!(si.pif, None);
        assert_eq!(si.read(0x18), Some(9));
        assert_eq!(si.next_due(), Some(4700));
        assert_eq!(si.last_poll(0), None);
        // Busy clears and MI.SI rises at 4,700 ticks, but the PIF still
        // holds direct reads until 6,320.
        si.advance(at(4700), &mut ram, None, layout);
        assert_eq!(si.read(0), Some(56));
        assert_eq!(si.read(0x18), Some(0x1008));
        assert_eq!(
            si.read_pif_word(word, at(4700), true),
            Some((0x1234_5678, 1620))
        );
        assert_eq!(si.read_pif_word(control, at(6319), true), Some((0, 1)));
        assert_eq!(si.next_due(), Some(6320));
        si.advance(at(6320), &mut ram, None, layout);
        // Preparation runs from the IRQ.
        assert_eq!(si.next_due(), Some(4700 + 48_400));
        assert_eq!(
            si.read_pif_word(word, at(6320), true),
            Some((0x1234_5678, 0))
        );
        assert!(si.write(0x18, 0, at(6321), &ram, layout, true));
        si.advance(at(200_000), &mut ram, None, layout);
        assert_eq!(si.read(0x18), Some(8));
        assert_eq!(si.last_poll(0), None);
        assert_eq!(ram[64..], [0xa5; 64]);
    }

    #[test]
    fn changing_a_pak_waits_for_si_and_preserves_the_sampled_reply() {
        use super::{PIF_RAM_ADDRESS, PakChange, PakChangeError};
        use crate::PhysicalAddress;
        let mut si = Si::cartridge(None);
        assert!(si.pak_bus_idle());
        si.change_pak(0, PakChange::InsertRumble).unwrap();
        let mut ram = vec![0; 128];
        let layout = RdramMap::Linear(ram.len());
        ram[..7].copy_from_slice(&[1, 3, 0, 0, 0, 0, 0xfe]);
        ram[63] = 1;
        let at = GuestTime::from_ticks;
        let busy = |si: &mut Si| {
            let encode = |si: &Si| {
                let mut state = Vec::new();
                si.encode(&mut state);
                si.encode_cartridge(&mut state);
                state
            };
            let before = encode(si);
            assert!(!si.pak_bus_idle());
            assert_eq!(
                si.change_pak(0, PakChange::Remove),
                Err(PakChangeError::Busy)
            );
            assert_eq!(
                si.change_pak(3, PakChange::InsertRumble),
                Err(PakChangeError::Busy)
            );
            assert_eq!(
                si.change_pak(4, PakChange::Remove),
                Err(PakChangeError::Busy)
            );
            assert_eq!(encode(si), before);
        };
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, false));
        busy(&mut si);
        si.advance(at(2), &mut ram, None, layout);
        assert!(si.pak_bus_idle());
        assert!(si.write(0, 64, at(3), &ram, layout, false));
        assert!(si.write(4, 0x7c0, at(4), &ram, layout, false));
        busy(&mut si);
        si.advance(at(6), &mut ram, None, layout);
        assert!(si.pak_bus_idle());
        assert_eq!(&ram[67..70], &[5, 0, 3]);
        assert!(si.write_pif_word(PhysicalAddress(PIF_RAM_ADDRESS), 0, at(7), false));
        busy(&mut si);
        si.advance(at(9), &mut ram, None, layout);
        assert!(si.pak_bus_idle());
        assert_eq!(si.change_pak(0, PakChange::Remove), Ok(None));
        assert_eq!(si.rumble_motor(), None);
    }

    #[test]
    fn standard_changes_never_replace_an_occupied_slot_or_a_transfer_pak() {
        use super::{Accessory, CONTROLLER_PAK_BYTES, PakChange, PakChangeError};
        let mut diagnostic = Si::default();
        assert!(!diagnostic.pak_bus_idle());
        assert_eq!(
            diagnostic.change_pak(4, PakChange::Remove),
            Err(PakChangeError::Unavailable)
        );

        let mut si = Si::cartridge(None);
        assert_eq!(
            si.change_pak(4, PakChange::Remove),
            Err(PakChangeError::InvalidPort)
        );
        for port in 0..4 {
            assert_eq!(
                si.change_pak(port, PakChange::Remove),
                Err(PakChangeError::Empty)
            );
            let original = [port as u8 + 1; CONTROLLER_PAK_BYTES];
            si.change_pak(port, PakChange::InsertController(&original))
                .unwrap();
            assert_eq!(
                si.change_pak(port, PakChange::InsertRumble),
                Err(PakChangeError::Occupied)
            );
        }
        for port in (0..4).rev() {
            let saved = si.change_pak(port, PakChange::Remove).unwrap().unwrap();
            assert_eq!(*saved, [port as u8 + 1; CONTROLLER_PAK_BYTES]);
        }
        assert!(si.set_extra_pak(
            2,
            Some(Accessory::TransferPak(None)),
            GuestTime::from_ticks(0)
        ));
        assert_eq!(
            si.change_pak(2, PakChange::Remove),
            Err(PakChangeError::TransferPak)
        );
        assert!(si.extra_transfer_pak(2).is_some());
    }

    #[test]
    fn pending_read_requires_the_issued_sample_and_programmed_destination() {
        let mut ram = vec![0; 128];
        let layout = RdramMap::Linear(ram.len());
        ram[..3].copy_from_slice(&[1, 4, 1]);
        ram[7] = 0xfe;
        ram[63] = 1;
        let mut si = Si::default();
        assert!(si.write(0x10, 0x7c0, GuestTime::from_ticks(0), &ram, layout, false));
        si.advance(GuestTime::from_ticks(2), &mut ram, None, layout);
        assert!(si.write(0, 64, GuestTime::from_ticks(3), &ram, layout, false));
        assert!(si.write(0x04, 0x7c0, GuestTime::from_ticks(4), &ram, layout, false));
        let time = GuestTime::from_ticks(5);
        let can_decode = |state: &Si| {
            let mut bytes = Vec::new();
            state.encode(&mut bytes);
            Si::decode(&mut Reader::new(&bytes), time).is_some()
        };
        assert!(can_decode(&si));
        let mut altered = si.clone();
        altered.sampled_at = None;
        assert!(!can_decode(&altered));
        let mut altered = si.clone();
        altered.pif = None;
        assert!(!can_decode(&altered));
        si.pending.as_mut().unwrap().rdram_destination = Some(72);
        assert!(!can_decode(&si));
    }

    #[test]
    fn the_x105_challenge_appends_its_digest_tag() {
        let mut plain = Si::cartridge(None);
        plain.enter_cold_handoff(crate::EepromMode::Timed);
        let mut x105 = plain.clone();
        x105.attach_x105_challenge();
        let mut without = Vec::new();
        plain.encode_cartridge(&mut without);
        let mut with = Vec::new();
        x105.encode_cartridge(&mut with);
        assert_eq!(with, [without.as_slice(), b"JCHL\0"].concat());
    }

    #[test]
    fn poll_preparation_expires_and_direct_edits_cancel_it() {
        let mut si = Si::cartridge(None);
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        ram[..8].copy_from_slice(&[1, 4, 1, 0, 0, 0, 0, 0xfe]);
        ram[63] = 1;
        assert!(si.write(0x10, 0x7c0, at(0), &ram, layout, true));
        si.advance(at(6320), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(6321), &ram, layout, true));
        let mut edited = si.clone();
        // Even writing the same word leaves the full-upload timing cohort.
        assert!(edited.write_pif_word(
            crate::PhysicalAddress(super::PIF_RAM_ADDRESS),
            0x0104_0100,
            at(6322),
            false
        ));
        edited.advance(at(6324), &mut ram, None, layout);
        assert!(edited.write(0x18, 0, at(6325), &ram, layout, true));
        assert_eq!(edited.next_due(), None);
        let encode = |si: &Si| {
            let mut bytes = Vec::new();
            si.encode_cartridge(&mut bytes);
            bytes
        };
        assert_eq!(si.next_due(), Some(53_100));
        si.advance(at(53_099), &mut ram, None, layout);
        assert_ne!(encode(&si), encode(&edited));
        si.advance(at(53_100), &mut ram, None, layout);
        assert_eq!(si.next_due(), None);
        assert!(!si.interrupt_pending());
        assert_eq!(encode(&si), encode(&edited));
    }

    pub(super) fn issue_reply(
        si: &mut Si,
        frame: &[u8],
        upload_at: u64,
        read_at: u64,
        timed: bool,
    ) -> [u8; 128] {
        let mut ram = [0; 128];
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        ram[..frame.len()].copy_from_slice(frame);
        ram[63] = 1;
        ram[64..].fill(0xa5);
        assert!(si.write(0, 0, at(upload_at), &ram, layout, timed));
        assert!(si.write(0x10, 0x7c0, at(upload_at), &ram, layout, timed));
        let upload_due = upload_at + if timed { UPLOAD_IRQ_TICKS } else { 2 };
        si.advance(at(upload_due), &mut ram, None, layout);
        assert!(si.write(0x18, 0, at(upload_due + 1), &ram, layout, timed));
        assert!(si.write(0, 64, at(read_at), &ram, layout, timed));
        assert!(si.write(4, 0x7c0, at(read_at), &ram, layout, timed));
        if timed {
            end_upload_hold(si, &mut ram);
        }
        assert_eq!(si.read(0x18), Some(1));
        assert!(!si.interrupt_pending());
        assert_eq!(&ram[64..], &[0xa5; 64]);
        ram
    }

    /// Run past the PIF's post-upload hold, which only delays direct reads,
    /// so that the next deadline is the transfer's.
    pub(super) fn end_upload_hold(si: &mut Si, ram: &mut [u8]) {
        let super::Joybus::Cartridge(cartridge) = &si.joybus else {
            return;
        };
        let transfer = si.pending.as_ref().map(|transfer| transfer.due.ticks());
        if let Some(hold) = cartridge
            .direct_read_ready
            .filter(|&hold| transfer.is_none_or(|due| hold < due))
        {
            let layout = RdramMap::Linear(ram.len());
            si.advance(GuestTime::from_ticks(hold), ram, None, layout);
        }
    }

    pub(super) fn complete_reply(si: &mut Si, ram: &mut [u8; 128], due: u64, reply: &[u8]) {
        let layout = RdramMap::Linear(ram.len());
        let at = GuestTime::from_ticks;
        assert_eq!(si.next_due(), Some(due));
        si.advance(at(due - 1), ram, None, layout);
        assert_eq!(si.read(0x18), Some(1));
        assert!(!si.interrupt_pending());
        assert_eq!(&ram[64..], &[0xa5; 64]);
        si.advance(at(due), ram, None, layout);
        assert_eq!(si.read(0x18), Some(0x1000));
        assert!(si.interrupt_pending());
        let mut expected = [0; 64];
        expected[..reply.len()].copy_from_slice(reply);
        assert_eq!(&ram[64..], &expected);
    }

    #[test]
    fn send_only_unknown_commands_leave_controller_and_next_channel_alone() {
        for port in 0..4 {
            for tx in [1, 3, 8] {
                let mut si = Si::cartridge(None);
                assert!(si.set_cartridge_controller(port, Some(ControllerState::default())));
                si.change_pak(port, super::PakChange::InsertRumble).unwrap();
                let mut frame = vec![0; port];
                frame.extend([tx, 0xc0, 0x42]);
                frame.resize(port + 2 + usize::from(tx), 0xfe);
                let next = frame.len();
                frame.extend([1, 3, 0, 7, 8, 9, 0xfe]);
                let mut ram = issue_reply(&mut si, &frame, 0, 10, false);
                frame[port + 1] = 0;
                frame[next + 1] = 0x83;
                complete_reply(&mut si, &mut ram, 12, &frame);
                assert!(si.last_poll(port).is_none());

                // No accidental Info command consuming the insertion latch.
                let mut info = vec![0; port];
                info.extend([1, 3, 0, 0, 0, 0, 0xfe]);
                let mut ram = issue_reply(&mut si, &info, 20, 30, false);
                info[port + 3..port + 6].copy_from_slice(&[5, 0, 3]);
                complete_reply(&mut si, &mut ram, 32, &info);
            }
        }
    }

    #[test]
    fn send_only_before_padded_read_keeps_each_port_independent() {
        for plugged in [false, true] {
            let mut si = Si::cartridge(None);
            let pad = ControllerState {
                buttons: 0x1000,
                x: 2,
                y: 3,
            };
            assert!(si.set_cartridge_controller(1, Some(pad)));
            assert!(si.set_cartridge_controller(2, plugged.then_some(pad)));
            assert!(si.set_cartridge_controller(3, Some(pad)));
            let mut frame = [
                0x81, 0xc1, 1, 0xaa, // counted skip
                3, 0xc0, 0x0f, 0, 0, // send only
                2, 5, 1, 0xfe, 9, 9, 9, 9, 9, // padded Read
                1, 3, 0, 0, 0, 0, 0xfe, // Info
            ];
            let mut ram = issue_reply(&mut si, &frame, 0, 10, false);
            frame[5] = 0;
            frame[10] = if plugged { 0x45 } else { 0x85 };
            if plugged {
                frame[13..17].copy_from_slice(&[0x10, 0, 2, 3]);
            }
            frame[21..24].copy_from_slice(&[5, 0, 2]);
            complete_reply(&mut si, &mut ram, 12, &frame);
        }
    }

    #[test]
    fn padded_reads_use_the_counted_window_on_each_controller() {
        for port in 0..4 {
            for (tx, rx) in [(1u8, 2u8), (2, 4), (15, 15)] {
                let mut si = Si::cartridge(None);
                let pad = ControllerState {
                    buttons: 0x8000,
                    x: 7,
                    y: -1,
                };
                assert!(si.set_cartridge_controller(port, Some(pad)));
                let mut frame = vec![0xfd; port];
                frame.extend([0xff, tx, rx | 0xc0, 1]);
                let start = port + 3 + usize::from(tx);
                frame.resize(start, 0xfe);
                frame.resize(start + usize::from(rx), 0xaa);
                frame.extend([0xfe, 1, 3, 0, 0, 0, 0]);
                let mut ram = issue_reply(&mut si, &frame, 0, 10, false);
                let received = usize::from(rx.min(4));
                frame[port + 2] = if rx > 4 { rx | 0x40 } else { rx };
                let expected = &[0x80, 0, 7, 0xff][..received];
                frame[start..start + received].copy_from_slice(expected);
                complete_reply(&mut si, &mut ram, 12, &frame);
                assert_eq!(si.last_poll(port).unwrap().1, expected);
            }
        }
    }

    #[test]
    fn empty_port_clears_stale_flags_on_a_send_only_packet() {
        let mut si = Si::cartridge(None);
        let frame = [0, 2, 0xc0, 0x42, 0x37, 1, 3, 0, 7, 8, 9, 0xfe];
        let mut ram = issue_reply(&mut si, &frame, 0, 10, false);
        let mut expected = frame;
        expected[2] = 0;
        expected[6] = 0x83;
        complete_reply(&mut si, &mut ram, 12, &expected);
    }

    #[test]
    fn short_pak_writes_reply_after_the_sent_prefix() {
        let mut si = Si::cartridge(None);
        si.attach_controller_pak(Box::new([0x55; CONTROLLER_PAK_BYTES]));
        // A three-byte write to block zero, followed by one reply byte.
        let write = [6, 1, 3, 0, 0, 0x12, 0x34, 0x56, 0xaa, 0xfe];
        let mut reply = write;
        let mut ram = issue_reply(&mut si, &write, 0, 10, false);
        reply[8] = 0xff; // Still waiting for identification.
        complete_reply(&mut si, &mut ram, 12, &reply);
        assert_eq!(&si.controller_pak_contents().unwrap()[..4], &[0x55; 4]);

        let info = [1, 3, 0, 0, 0, 0, 0xfe];
        let mut ram = issue_reply(&mut si, &info, 20, 30, false);
        complete_reply(&mut si, &mut ram, 32, &[1, 3, 0, 5, 0, 3, 0xfe]);

        let mut ram = issue_reply(&mut si, &write, 40, 50, false);
        reply[8] = 0;
        complete_reply(&mut si, &mut ram, 52, &reply);
        assert_eq!(
            &si.controller_pak_contents().unwrap()[..4],
            &[0x12, 0x34, 0x56, 0x55]
        );
    }

    #[test]
    fn timed_pak_block_reads_and_writes_take_their_wire_time() {
        // libultra's frames: a NOP, the TX and RX lengths, the command, the
        // block address, 32 data bytes and the data CRC slot. 0xd1 is the
        // CRC of 32 0x5a bytes.
        const SERVICE: u64 = 2 * (19_500 + 46_500);
        let mut write = [0x5a; 40];
        write[..6].copy_from_slice(&[0xff, 0x23, 0x01, 0x03, 0, 0]);
        write[38] = 0xaa;
        write[39] = 0xfe;
        let mut written = write;
        written[38] = 0xd1;
        let mut read = [0xaa; 40];
        read[..6].copy_from_slice(&[0xff, 0x03, 0x21, 0x02, 0, 0]);
        read[39] = 0xfe;
        let mut read_back = written;
        read_back[..6].copy_from_slice(&read[..6]);

        let pak = |connected: bool| {
            let mut si = Si::cartridge(None);
            assert!(si.set_cartridge_controller(0, connected.then(ControllerState::default)));
            si.attach_controller_pak(Box::new([0; CONTROLLER_PAK_BYTES]));
            let super::Joybus::Cartridge(cartridge) = &mut si.joybus else {
                unreachable!()
            };
            assert_eq!(cartridge.controller_pak.as_mut().unwrap().status(), 3);
            si
        };

        let mut si = pak(true);
        let mut ram = issue_reply(&mut si, &write, 0, 10_000, true);
        complete_reply(&mut si, &mut ram, 10_000 + SERVICE, &written);
        let mut ram = issue_reply(&mut si, &read, 200_000, 205_000, true);
        complete_reply(&mut si, &mut ram, 205_000 + SERVICE, &read_back);

        // A controller without a Pak still answers the whole block, with a
        // complemented CRC: 0x2e is !0xd1.
        let mut si = Si::cartridge(None);
        assert!(si.set_cartridge_controller(0, Some(ControllerState::default())));
        let mut ram = issue_reply(&mut si, &write, 0, 10_000, true);
        let mut absent = write;
        absent[38] = 0x2e;
        complete_reply(&mut si, &mut ram, 10_000 + SERVICE, &absent);

        // Port 3, behind two channel skips, times the same.
        let mut si = Si::cartridge(None);
        assert!(si.set_cartridge_controller(2, Some(ControllerState::default())));
        let mut third = [0; 42];
        third[2..].copy_from_slice(&write);
        let mut ram = issue_reply(&mut si, &third, 0, 10_000, true);
        let mut answered = third;
        answered[40] = 0x2e;
        complete_reply(&mut si, &mut ram, 10_000 + SERVICE, &answered);

        // Without a controller, and on the untimed path, the reply keeps
        // the two-tick fallback.
        for (connected, timed) in [(false, true), (true, false)] {
            let mut si = pak(connected);
            issue_reply(&mut si, &write, 0, 10_000, timed);
            assert_eq!(si.next_due(), Some(10_002));
        }
    }

    #[test]
    fn a_rejected_eeprom_retrigger_never_requests_a_second_dma_span() {
        let frame = [0, 0, 0, 0, 1, 3, 0, 0xaa, 0xaa, 0xaa, 0xfe];
        for (timed, register) in [(false, 4), (false, 0x10), (true, 4), (true, 0x10)] {
            let mut si = Si::cartridge(Some(Box::new([0xff; 512])));
            let mut ram = issue_reply(&mut si, &frame, 0, 6_100, timed);
            let layout = RdramMap::Linear(ram.len());
            let at = GuestTime::from_ticks;
            let due = if timed {
                UPLOAD_IRQ_TICKS + 25_050 + 35_500
            } else {
                6_102
            };
            let span = si.rdram_span().unwrap();
            assert_eq!(si.requested_span(register, 0x7c0, timed).is_none(), timed);
            assert_eq!(
                si.write(register, 0x7c0, at(due - 1), &ram, layout, timed),
                timed
            );
            assert_eq!(si.rdram_span(), Some(span));
            assert_eq!(si.next_due(), Some(due));
            assert!(!si.interrupt_pending());
            assert_eq!(si.read(0x18), Some(if timed { 9 } else { 1 }));
            si.advance(at(due), &mut ram, None, layout);
            assert_eq!(&ram[71..74], &[0, 0x80, 0]);
            assert!(si.interrupt_pending());
            assert!(si.requested_span(register, 0x7c0, timed).is_some());
        }
    }

    #[test]
    fn isolated_eeprom_status_and_read_wait_for_preparation_and_service() {
        for (capacity, id) in [(512, 0x80), (2048, 0xc0)] {
            let mut initial = vec![0xff; capacity];
            initial[capacity - 8..].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            let mut si = Si::cartridge(Some(initial.into_boxed_slice()));
            let mut ram = issue_reply(
                &mut si,
                &[0, 0, 0, 0, 1, 3, 0, 0xaa, 0xaa, 0xaa, 0xfe],
                0,
                6_100,
                true,
            );
            complete_reply(
                &mut si,
                &mut ram,
                UPLOAD_IRQ_TICKS + 25_050 + 35_500,
                &[0, 0, 0, 0, 1, 3, 0, 0, id, 0, 0xfe],
            );
            assert_eq!(si.next_due(), None);

            // A longer gap after WR64B still leaves the full reply interval.
            let request = [
                0, 0, 0, 0, 2, 8, 4, 0xff, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xfe,
            ];
            let mut ram = issue_reply(&mut si, &request, 70_000, 115_000, true);
            complete_reply(
                &mut si,
                &mut ram,
                115_000 + 54_500,
                &[0, 0, 0, 0, 2, 8, 4, 0xff, 1, 2, 3, 4, 5, 6, 7, 8, 0xfe],
            );
            assert_eq!(si.next_due(), None);
        }
    }

    #[test]
    fn eeprom_preparation_overlaps_the_gap_after_upload_only_once() {
        // Accu64 #589 reports requested waits. These are representative
        // issue gaps in Count, including time to acknowledge and start RD.
        let mut padded_status = [0xff; 63];
        padded_status[..8].copy_from_slice(&[0, 0, 0, 0, 0xff, 1, 3, 0]);
        padded_status[12] = 0xfe; // One FF after the three receive bytes.
        let padded_read = [0, 0, 0, 0, 0xff, 2, 8, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xfe];
        for (request, service, observations) in [
            (
                &padded_status[..],
                35_500,
                [30_251..=30_529, 22_468..=22_584, 17_710..=17_821],
            ),
            (
                &padded_read[..],
                54_100,
                [39_662..=39_753, 31_754..=31_857, 26_978..=27_084],
            ),
            // Drop the extra FF for stock READ, keeping all four skips.
            (
                &[0, 0, 0, 0, 2, 8, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xfe][..],
                54_500,
                [39_362..=39_494, 31_466..=31_561, 27_218..=27_324],
            ),
        ] {
            for (gap, observed) in [400, 8_275, 30_720].into_iter().zip(observations) {
                let mut si = Si::cartridge(Some(vec![0; 512].into_boxed_slice()));
                let read = UPLOAD_IRQ_TICKS + 2 * gap;
                let mut ram = issue_reply(&mut si, request, 0, read, true);
                let end = si.next_due().unwrap();
                assert!(observed.contains(&((end - read) / 2)));
                let mut expected = request.to_vec();
                if request == padded_status {
                    expected[8..11].copy_from_slice(&[0, 0x80, 0]);
                }
                complete_reply(&mut si, &mut ram, end, &expected);
                let layout = RdramMap::Linear(ram.len());
                let again = GuestTime::from_ticks(end + 1);
                assert!(si.write(0x18, 0, again, &ram, layout, true));
                assert!(si.write(0, 64, again, &ram, layout, true));
                ram[64..].fill(0xa5);
                assert!(si.write(4, 0x7c0, again, &ram, layout, true));
                complete_reply(&mut si, &mut ram, end + 1 + service, &expected);
            }
        }
    }

    #[test]
    fn eeprom_write_tracks_the_measured_short_and_settled_gaps() {
        // Accu64 #585 SC64. Choose a gap inside each measured WR IRQ
        // to RD issue interval. Check both raw IRQ intervals in Count.
        let request = [0, 0, 0, 0, 10, 1, 5, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0xfe];
        for (gap, from_upload, from_read) in [
            (72, 41_040..=41_094, 40_976..=41_014),
            (8_234, 41_042..=41_131, 32_816..=32_889),
            (49_195, 77_715..=77_806, 28_527..=28_606),
        ] {
            let mut si = Si::cartridge(Some(vec![0; 512].into_boxed_slice()));
            let read = UPLOAD_IRQ_TICKS + 2 * gap;
            let mut ram = issue_reply(&mut si, &request, 0, read, true);
            let end = si.next_due().unwrap();
            assert!(from_upload.contains(&((end - UPLOAD_IRQ_TICKS) / 2)));
            assert!(from_read.contains(&((end - read) / 2)));
            complete_reply(&mut si, &mut ram, end, &request);
            assert_eq!(si.next_due(), Some(read + 562_500));
        }
    }

    #[test]
    fn isolated_eeprom_write_reply_and_programming_keep_separate_deadlines_on_clone() {
        let at = GuestTime::from_ticks;
        let write_at = 10_000;
        let program_due = write_at + 562_500;
        let request = [
            0, 0, 0, 0, 10, 1, 5, 0xff, 1, 2, 3, 4, 5, 6, 7, 8, 0xaa, 0xfe,
        ];
        let mut accepted = request;
        accepted[16] = 0;
        let mut rejected = request;
        rejected[8] = 0x99;
        let mut busy_reply = rejected;
        busy_reply[16] = 0x80;

        for capacity in [512, 2048] {
            let block = capacity - 8..capacity;
            let mut si = Si::cartridge(Some(vec![0xff; capacity].into_boxed_slice()));
            let ram = issue_reply(&mut si, &request, 0, write_at, true);
            assert!(si.eeprom_programming());
            assert_eq!(&si.eeprom_contents().unwrap()[block.clone()], &[0xff; 8]);
            let mut restored = si.clone();
            for pending in [&mut si, &mut restored] {
                let mut ram = ram;
                complete_reply(
                    pending,
                    &mut ram,
                    UPLOAD_IRQ_TICKS + 25_050 + 57_100,
                    &accepted,
                );
                assert!(pending.eeprom_programming());
                assert_eq!(pending.next_due(), Some(program_due));

                // This second write sees busy at issue. Its reply is still in
                // flight when the first write programs the EEPROM.
                let mut ram = issue_reply(
                    pending,
                    &rejected,
                    program_due - 7_000,
                    program_due - 1,
                    true,
                );
                let layout = RdramMap::Linear(ram.len());
                pending.advance(at(program_due - 1), &mut ram, None, layout);
                assert_eq!(
                    &pending.eeprom_contents().unwrap()[block.clone()],
                    &[0xff; 8]
                );
                pending.advance(at(program_due), &mut ram, None, layout);
                assert_eq!(pending.read(0x18), Some(1));
                assert!(!pending.interrupt_pending());
                assert_eq!(&ram[64..], &[0xa5; 64]);
                assert!(!pending.eeprom_programming());
                assert_eq!(
                    &pending.eeprom_contents().unwrap()[block.clone()],
                    &[1, 2, 3, 4, 5, 6, 7, 8]
                );

                complete_reply(
                    pending,
                    &mut ram,
                    program_due - 7_000 + UPLOAD_IRQ_TICKS + 25_050 + 57_100,
                    &busy_reply,
                );
                assert_eq!(pending.next_due(), None);
                assert!(!pending.eeprom_programming());
                assert_eq!(
                    &pending.eeprom_contents().unwrap()[block.clone()],
                    &[1, 2, 3, 4, 5, 6, 7, 8]
                );
            }
        }
    }

    #[test]
    fn buffered_eeprom_publishes_one_complete_block_with_the_si_reply() {
        // Block 0xff aliases the final block on either device. An isolated
        // WRITE waits for preparation and service. A combined controller
        // ID and WRITE uses the ordinary two-tick reply.
        let write = [10, 1, 5, 0xff, 1, 2, 3, 4, 5, 6, 7, 8, 0xaa, 0xfe];
        let read_at = 10_000;
        for (capacity, prefix, reply_due) in [
            (512, &[0; 4][..], UPLOAD_IRQ_TICKS + 25_050 + 57_100),
            (2048, &[1, 3, 0, 0xaa, 0xaa, 0xaa, 0, 0, 0][..], read_at + 2),
        ] {
            let initial = vec![0x52; capacity];
            let mut si = Si::cartridge(Some(initial.clone().into_boxed_slice()));
            si.enter_cold_handoff(crate::EepromMode::Buffered);
            let request = [prefix, &write].concat();
            let mut ram = issue_reply(&mut si, &request, 0, read_at, true);
            let layout = RdramMap::Linear(ram.len());
            si.advance(GuestTime::from_ticks(reply_due - 1), &mut ram, None, layout);
            assert!(si.eeprom_programming());
            assert_eq!(si.eeprom_contents(), Some(initial.as_slice()));
            assert_eq!(&ram[64..], &[0xa5; 64]);

            let mut reply = request;
            reply[prefix.len() + 12] = 0;
            if prefix[0] == 1 {
                reply[3..6].copy_from_slice(&[5, 0, 2]);
            }
            complete_reply(&mut si, &mut ram, reply_due, &reply);
            assert!(!si.eeprom_programming());
            let mut expected = initial;
            expected[capacity - 8..].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
            assert_eq!(si.eeprom_contents(), Some(expected.as_slice()));
            assert_eq!(si.next_due(), None);
        }
    }

    #[test]
    fn a_controller_gives_a_game_id_no_response() {
        // The request libdragon's pixelfx_send_game_id builds.
        let request = [
            11, 1, 0x1d, 0x47, 1, 0x53, 0xc6, 0x53, 0xc6, 0, 0, 0x43, 0x30, 0xaa, 0xfe,
        ];
        let mut reply = request;
        reply[1] = 0x81;
        let mut si = Si::cartridge(None);
        let mut ram = issue_reply(&mut si, &request, 0, 6_400, true);
        complete_reply(&mut si, &mut ram, 6_402, &reply);
        assert_eq!(si.next_due(), None);
    }

    #[test]
    fn unqualified_eeprom_replies_keep_the_two_tick_interval() {
        let status = [0, 0, 0, 0, 1, 3, 0, 0xaa, 0xaa, 0xaa, 0xfe];
        let status_reply = [0, 0, 0, 0, 1, 3, 0, 0, 0x80, 0, 0xfe];
        let cases: [(bool, bool, &[u8], &[u8]); 5] = [
            (false, true, &status, &status_reply),
            (
                true,
                false,
                &status,
                &[0, 0, 0, 0, 1, 0x83, 0, 0xaa, 0xaa, 0xaa, 0xfe],
            ),
            (
                true,
                true,
                &[
                    1, 3, 0, 0xaa, 0xaa, 0xaa, 0, 0, 0, 1, 3, 0, 0xaa, 0xaa, 0xaa, 0xfe,
                ],
                &[1, 3, 0, 5, 0, 2, 0, 0, 0, 1, 3, 0, 0, 0x80, 0, 0xfe],
            ),
            (
                true,
                true,
                &[0, 0, 0, 0, 1, 3, 0xff, 0xaa, 0xaa, 0xaa, 0xfe],
                &[0, 0, 0, 0, 1, 3, 0xff, 0, 0x80, 0, 0xfe],
            ),
            (
                true,
                true,
                &[0, 0, 0, 0, 1, 4, 0, 0xaa, 0xaa, 0xaa, 0xaa, 0xfe],
                &[0, 0, 0, 0, 1, 0x44, 0, 0, 0x80, 0, 0xaa, 0xfe],
            ),
        ];
        for (timed, attached, frame, reply) in cases {
            let mut si = Si::cartridge(attached.then(|| vec![0xff; 512].into_boxed_slice()));
            let mut ram = issue_reply(&mut si, frame, 0, 6_400, timed);
            complete_reply(&mut si, &mut ram, 6_402, reply);
            assert_eq!(si.next_due(), None);
        }
    }
}
