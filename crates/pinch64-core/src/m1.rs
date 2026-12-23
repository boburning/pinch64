// SPDX-License-Identifier: GPL-3.0-or-later

mod ai;
mod codec;
mod si;
mod vi;

pub(crate) use ai::Ai;
pub use ai::AudioBatch;
pub use codec::SnapshotError;
pub(crate) use si::Si;
pub use si::{
    Accessory, CONTROLLER_PAK_BYTES, CartridgeClock, GUEST_TICKS_PER_SECOND, GameBoyCartridge,
    GameBoyCartridgeError, GameBoyClock, GameBoyMapper, PakChange, PakChangeError,
};
pub use si::{
    ControllerPolls, ControllerState, MOUSE_BUTTONS, MouseInput, SnapStationStatus, Utterance,
    VoiceOutcomes,
};
pub use vi::{VideoError, VideoFrame};

use crate::{GuestTime, Machine, RunReport, RunRequest, ri::RdramMap};

// The direct diagnostic treats one retirement as one nominal VR4300 tick.
// Device progress is deterministic. The CPU pipeline is outside this clock model.
const CPU_HZ: u128 = 93_750_000;
pub(crate) const NTSC_VIDEO_HZ: u128 = 48_681_818;
pub(crate) const PAL_VIDEO_HZ: u32 = 49_656_530;

fn cpu_ticks(video_clocks: u128) -> u128 {
    cpu_ticks_at(video_clocks, NTSC_VIDEO_HZ)
}

pub(crate) fn cpu_ticks_at(video_clocks: u128, clock_hz: u128) -> u128 {
    (video_clocks * CPU_HZ).div_ceil(clock_hz)
}

/// The last video clock reached by CPU tick `ticks`, the inverse of
/// [`cpu_ticks_at`].
pub(crate) fn video_clocks_at(ticks: u128, clock_hz: u128) -> u128 {
    ticks * clock_hz / CPU_HZ
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Devices {
    vi: vi::Vi,
    si: si::Si,
    ai: ai::Ai,
}

impl Devices {
    const MAX_ENCODED: usize = vi::Vi::MAX_ENCODED + si::Si::MAX_ENCODED + ai::Ai::MAX_ENCODED;

    pub(crate) fn encode(&self, bytes: &mut Vec<u8>) {
        self.vi.encode(bytes);
        self.si.encode(bytes);
        self.ai.encode(bytes);
    }

    fn decode(reader: &mut codec::Reader<'_>, time: GuestTime) -> Option<Self> {
        Some(Self {
            vi: vi::Vi::decode(reader, time.ticks())?,
            si: si::Si::decode(reader, time)?,
            ai: ai::Ai::decode(reader, time.ticks())?,
        })
    }

    pub(crate) fn read(&self, address: u32, time: GuestTime) -> Option<u32> {
        match address & 0xfff0_0000 {
            0x0440_0000 => self.vi.read(address - 0x0440_0000, time.ticks()),
            0x0450_0000 => self.ai.read(address - 0x0450_0000),
            0x0480_0000 => self.si.read(address - 0x0480_0000),
            _ => None,
        }
    }

    pub(crate) fn write(&mut self, address: u32, value: u32, time: GuestTime, ram: &[u8]) -> bool {
        let layout = RdramMap::Linear(ram.len());
        match address & 0xfff0_0000 {
            0x0440_0000 => self.vi.write(address - 0x0440_0000, value),
            0x0450_0000 => self
                .ai
                .write(address - 0x0450_0000, value, time.ticks(), layout),
            0x0480_0000 => self
                .si
                .write(address - 0x0480_0000, value, time, ram, layout, false),
            _ => false,
        }
    }

    pub(crate) fn advance(&mut self, time: GuestTime, ram: &mut [u8]) {
        let layout = RdramMap::Linear(ram.len());
        self.si.advance(time, ram, None, layout);
        self.ai.advance(time.ticks(), ram, layout);
        self.vi.advance(time.ticks(), ram);
    }
}

impl Machine {
    /// Nominal field rate for the fixed M1 direct-load NTSC profile.
    ///
    /// Divide video clocks per second by video clocks per field for fields per second.
    /// Frontends can use this to describe the output cadence. Guest execution still
    /// reaches a field at the boundary reported by `run_to_field`.
    pub const fn m1_nominal_field_rate() -> (u32, u32) {
        (NTSC_VIDEO_HZ as u32, vi::CLOCKS_PER_FIELD as u32)
    }

    /// Run at most `instruction_budget` retirements to the next video field.
    ///
    /// The M1 profile stops at its nominal NTSC field boundary. The cartridge
    /// profile stops after the tick whose VI line starts the active image
    /// (`VI_V_VIDEO` start), with RDRAM and `video_registers` as the scanout
    /// would see them. `EventDue` marks the field. A budget stop, interrupt
    /// delivery, RDP output or CPU fault can occur first; calling again
    /// continues without changing guest behavior. Returns `None` for profiles
    /// without a video interface.
    /// E20 research: the next VI field start as a request event.
    #[cfg(feature = "e20-research")]
    pub fn e20_next_field(&self) -> Option<GuestTime> {
        self.devices
            .as_ref()?
            .vi
            .next_field()
            .map(GuestTime::from_ticks)
    }

    pub fn run_to_field(&mut self, instruction_budget: u64) -> Option<RunReport> {
        if self.devices.is_none() {
            return self.run_to_vi_field(instruction_budget);
        }
        let at = self.devices.as_ref()?.vi.next_field();
        Some(self.run(RunRequest {
            stop_at: None,
            instruction_budget,
            event_at: at.map(GuestTime::from_ticks),
        }))
    }

    /// Last completed scanout. Reading it does not advance the machine.
    pub fn video_frame(&self) -> Result<Option<&VideoFrame>, VideoError> {
        self.devices.as_ref().map_or(Ok(None), |d| d.vi.frame())
    }

    /// Connect a controller at port 1 if absent and set its held input. The
    /// input is sampled at a Joybus read request.
    /// Returns `false`, changing nothing, without a controller port, while
    /// the mouse holds port 1, or inside a tick whose host-rendered RDP
    /// submission has not finished: host input is accepted only at finished
    /// tick boundaries.
    pub fn set_controller(&mut self, state: ControllerState) -> bool {
        if self.input_closed() {
            return false;
        }
        let si = self
            .devices
            .as_mut()
            .map(|devices| &mut devices.si)
            .or(self.cartridge_si.as_mut());
        si.is_some_and(|si| si.set_controller(state))
    }

    /// Connect, update or disconnect a standard controller in port 2, 3 or 4.
    ///
    /// `port` counts from 0, so 1–3 name ports 2–4. See
    /// [`Self::set_cartridge_controller`] for occupancy and input semantics.
    pub fn set_extra_controller(&mut self, port: usize, input: Option<ControllerState>) -> bool {
        port != 0 && self.set_cartridge_controller(port, input)
    }

    /// Connect, update or disconnect a standard cartridge controller in any
    /// of the four ports, numbered from 0. `Some` sets the held input, which
    /// a Joybus read request samples.
    /// A controller connected while its port was empty starts with a
    /// centered origin. `None` removes it, and the port then answers no
    /// device. Returns `false`, changing nothing, for another port, without
    /// cartridge SI, or inside an unfinished tick, as `set_controller` does.
    /// Connecting one makes the next read take an unsupported exit if the
    /// configured frame, or a configuring SI write still in flight, sends that
    /// port a command a controller does not accept.
    pub fn set_cartridge_controller(
        &mut self,
        port: usize,
        input: Option<ControllerState>,
    ) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.set_cartridge_controller(port, input))
    }

    /// Whether the current tick is finished and cartridge SI has no pending
    /// DMA or direct PIF write. Returns `false` without cartridge SI.
    pub fn pak_bus_idle(&self) -> bool {
        !self.input_closed() && self.cartridge_si.as_ref().is_some_and(Si::pak_bus_idle)
    }

    /// Change one standard cartridge controller slot at a finished tick with
    /// idle SI. Ports are zero-based. Removal returns any outgoing card bytes.
    pub fn change_pak(
        &mut self,
        port: usize,
        change: PakChange<'_>,
    ) -> Result<Option<Box<[u8; CONTROLLER_PAK_BYTES]>>, PakChangeError> {
        if self.input_closed() {
            return Err(PakChangeError::Busy);
        }
        self.cartridge_si
            .as_mut()
            .ok_or(PakChangeError::Unavailable)?
            .change_pak(port, change)
    }

    /// Insert, replace or remove the accessory in the Pak slot of port 2, 3
    /// or 4, numbered as in [`Self::set_extra_controller`]. The slot keeps
    /// its accessory while the port is empty; the accessory answers only
    /// through a connected controller. An inserted accessory, a Controller
    /// Pak with these contents, a Rumble Pak with its motor stopped, an
    /// unpowered Transfer Pak or a Bio Sensor whose pulse counts from this
    /// tick, reports its insertion on the next status
    /// request that controller answers, and again after the port's
    /// controller is connected or disconnected, which also stops a Rumble
    /// Pak's motor and powers a Transfer Pak down. Returns `false`,
    /// changing nothing, for another port, without cartridge SI, or inside
    /// an unfinished tick.
    pub fn set_extra_pak(&mut self, port: usize, accessory: Option<Accessory>) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.set_extra_pak(port, accessory, self.cpu.time))
    }

    /// Plug a Voice Recognition Unit, reset and with an empty dictionary,
    /// into port 2, 3 or 4 (`port` 1–3), numbered as in
    /// [`Self::set_extra_controller`]. The port then answers as the unit and
    /// refuses a controller. Returns `false`, changing nothing, for another
    /// port, without cartridge SI, inside an unfinished tick, with a unit
    /// already plugged in, or while that port has a controller or a Pak.
    /// The port's Pak slot then refuses accessories.
    pub fn attach_voice_unit(&mut self, port: usize) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.attach_voice(port))
    }

    /// Tell the Voice Recognition Unit what the player said. It answers the
    /// guest's next result request with that dictionary word, or with no
    /// match. Returns `false`, changing nothing, without a unit, inside an
    /// unfinished tick, when the unit is not listening or already heard
    /// something, or for a word index outside its dictionary.
    pub fn say(&mut self, utterance: Utterance) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.hear(utterance))
    }

    /// The Voice Recognition Unit's dictionary words in loading order, as
    /// the guest passed them, or `None` without a unit.
    pub fn voice_words(&self) -> Option<&[Box<[u8]>]> {
        self.cartridge_si.as_ref()?.voice_words()
    }

    /// How many utterances the Voice Recognition Unit delivered to the
    /// guest and how many init, start, stop or a reset discarded before the
    /// guest read them, or `None` without a unit.
    pub fn voice_outcomes(&self) -> Option<VoiceOutcomes> {
        self.cartridge_si.as_ref()?.voice_outcomes()
    }

    /// The port of the Voice Recognition Unit, numbered as in
    /// [`Self::attach_voice_unit`], or `None` without one.
    pub fn voice_unit_port(&self) -> Option<usize> {
        self.cartridge_si.as_ref()?.voice_port()
    }

    /// Whether the Voice Recognition Unit is listening and has heard
    /// nothing yet.
    pub fn voice_listening(&self) -> bool {
        self.cartridge_si
            .as_ref()
            .is_some_and(|si| si.voice_listening())
    }

    /// Plug an N64 Mouse, with no motion and no buttons held, into `port`
    /// (0–3, port 1 first), unplugging the controller there. The port then
    /// answers as the mouse and refuses a controller. Returns `false`,
    /// changing nothing, for another port, without cartridge SI, inside an
    /// unfinished tick, with a mouse already plugged in, or while that port
    /// has a Pak or the Voice Recognition Unit. The port's Pak slot then
    /// refuses accessories.
    pub fn attach_mouse(&mut self, port: usize) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.attach_mouse(port))
    }

    /// Hold the mouse's buttons (A and B, see [`MOUSE_BUTTONS`]) and add
    /// its motion since the previous input. The guest's next read returns
    /// the motion summed since its previous read, each axis saturating at a
    /// signed byte. Returns `false`, changing nothing, without a mouse or
    /// inside an unfinished tick.
    pub fn move_mouse(&mut self, input: MouseInput) -> bool {
        if self.input_closed() {
            return false;
        }
        self.cartridge_si
            .as_mut()
            .is_some_and(|si| si.move_mouse(input))
    }

    /// The port of the mouse, numbered as in [`Self::attach_mouse`], or
    /// `None` without one.
    pub fn mouse_port(&self) -> Option<usize> {
        self.cartridge_si.as_ref()?.mouse_port()
    }

    /// Committed contents of the Controller Pak in port 2, 3 or 4 (`port`
    /// 1–3), or `None` without one.
    pub fn extra_controller_pak(&self, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.cartridge_si
            .as_ref()?
            .extra_controller_pak_contents(port)
    }

    /// The Transfer Pak in port 2, 3 or 4 (`port` 1–3): `Some(None)` when it
    /// is empty, `Some(Some(cartridge))` with the Game Boy cartridge in it,
    /// and `None` without a Transfer Pak there. The cartridge's
    /// [`GameBoyCartridge::save`] holds its committed battery-backed RAM.
    /// Its clock, if any, has counted up to its last update; call
    /// [`GameBoyCartridge::clock_at`] with the machine's time to read it, and
    /// [`GameBoyCartridge::settle_clock`] on a copy before inserting it.
    pub fn extra_transfer_pak(&self, port: usize) -> Option<Option<&GameBoyCartridge>> {
        self.cartridge_si.as_ref()?.extra_transfer_pak(port)
    }

    /// The beats per minute of a Bio Sensor in controller `port + 1`
    /// (`port` 0–3), or `None` without one there.
    pub fn bio_sensor(&self, port: usize) -> Option<u16> {
        self.cartridge_si.as_ref()?.bio_sensor(port)
    }

    /// The Snap Station in controller `port + 1` (`port` 0–3), or `None`
    /// without one there.
    pub fn snap_station(&self, port: usize) -> Option<SnapStationStatus> {
        self.cartridge_si.as_ref()?.snap_station(port)
    }

    /// Whether the Rumble Pak in port 2, 3 or 4 (`port` 1–3) runs its motor,
    /// or `None` without a Rumble Pak there.
    pub fn extra_rumble_motor(&self, port: usize) -> Option<bool> {
        self.cartridge_si.as_ref()?.extra_rumble_motor(port)
    }

    /// Host input is accepted only at finished tick boundaries.
    pub(crate) fn input_closed(&self) -> bool {
        self.dp
            .as_ref()
            .is_some_and(crate::dp::Dpc::tick_unfinished)
    }

    /// Pre-instruction time of the latest controller read request, suitable for replay.
    pub fn last_controller_sample(&self) -> Option<GuestTime> {
        self.devices
            .as_ref()
            .map(|devices| &devices.si)
            .or(self.cartridge_si.as_ref())?
            .last_sample()
    }

    /// Start a fresh window for [`Self::cartridge_polls`]. This does not
    /// clear the historical reply returned by [`Self::last_cartridge_poll`].
    pub fn begin_cartridge_polls(&mut self) {
        if let Some(si) = &mut self.cartridge_si {
            si.begin_poll_window();
        }
    }

    /// Connected polls of controller `port` (0–3) since the last call to
    /// [`Self::begin_cartridge_polls`]. Returns None outside a window or
    /// when the port had no polls. Restoring a snapshot ends the window.
    pub fn cartridge_polls(&self, port: usize) -> Option<ControllerPolls<'_>> {
        self.cartridge_si.as_ref()?.polls(port)
    }

    /// Latest connected Joybus poll on cartridge controller `port` (0–3).
    /// Returns the RD64B issue tick and the bytes actually received by the
    /// PIF, excluding any timeout suffix. A disconnect leaves this historical
    /// observation intact. Other profiles and never-polled ports return None.
    pub fn last_cartridge_poll(&self, port: usize) -> Option<(GuestTime, &[u8])> {
        self.cartridge_si.as_ref()?.last_poll(port)
    }

    /// PCM generated by AI, before host consumption or resampling: the oldest
    /// captured batch (see [`Self::take_audio`]).
    pub fn audio_samples(&self) -> Option<&AudioBatch> {
        self.devices
            .as_ref()
            .map(|devices| &devices.ai)
            .or(self.cartridge_ai.as_ref())?
            .output()
    }

    /// Drain the oldest batch of the audio capture. The guest and its state
    /// digest are unchanged. A cartridge capture holds one batch per
    /// contiguous AI rate, so call this until it returns `None`; the M1
    /// direct-load profile keeps one batch and marks it incomplete at a rate
    /// change. Callers should handle an incomplete capture before delivery.
    pub fn take_audio(&mut self) -> Option<AudioBatch> {
        self.devices
            .as_mut()
            .map(|devices| &mut devices.ai)
            .or(self.cartridge_ai.as_mut())?
            .take_output()
    }
}
