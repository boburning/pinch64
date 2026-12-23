// SPDX-License-Identifier: GPL-3.0-or-later

//! A game played with another player through [`pinch64_room`], on the worker
//! thread in place of an ordinary session. Both machines start alike and get
//! the same controllers for every request, so nothing here may depend on the
//! profile, the time of day or what this player does outside the game.

use std::net::SocketAddr;

use pinch64_host::movie::{Cartridge, Render};
use pinch64_host::script::Start as Boot;
use pinch64_host::session::{Contract, ContractParts, Timeline, host_build, renderer_build};
use pinch64_room::{Arrival, Error, Guest, Host, Invite, Offer, Reason, Room};

use super::*;

/// How long a guest tries to reach its host.
const JOIN_WAIT: Duration = Duration::from_secs(10);
/// How often a wait looks for a request to stop.
const LOOK: Duration = Duration::from_millis(50);
/// A wait for the other player that is worth telling this one.
const NOTICED_WAIT: Duration = Duration::from_millis(250);

/// Who plays a controller port in a room.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomSeat {
    #[default]
    Empty,
    Host,
    Guest,
}

/// This player's side of a room. Each player's own controllers, from the
/// first on, play that player's ports in order.
pub enum RoomPlan {
    Host {
        /// An address of this computer that the guest can reach. Port 0
        /// takes any free one.
        address: SocketAddr,
        ports: [RoomSeat; gamepad::PORTS],
        /// Both players' controllers apply this many requests late, at most
        /// [`MAX_DELAY`](pinch64_room::MAX_DELAY).
        delay: u32,
    },
    Join(Invite),
}

/// Why no room was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomProblem {
    /// This computer refused the address, or these ports or this delay make
    /// no room.
    Setup,
    /// Nothing answered at the invitation's address.
    NoAnswer,
    /// The invitation is not for a room that is open there now.
    Closed,
    /// The host runs another version of Pinch64.
    OtherVersion,
    /// The host is taking nobody else right now.
    Busy,
    /// The players have different games or Pinch64 builds. The error log
    /// names every difference.
    Differs,
    /// The other player went away, or took too long.
    Gone,
}

impl From<&Error> for RoomProblem {
    fn from(error: &Error) -> Self {
        match error {
            Error::Terms(_) | Error::Setup(_) => Self::Setup,
            Error::NoAnswer => Self::NoAnswer,
            Error::OtherHost | Error::NotInvited => Self::Closed,
            Error::OtherVersion => Self::OtherVersion,
            Error::Busy => Self::Busy,
            Error::Differs(_) => Self::Differs,
            Error::TooLate | Error::Gone(_) => Self::Gone,
        }
    }
}

fn problem(error: &Error) -> Problem {
    report_error!("room: {error}");
    Problem::Room(error.into())
}

/// A room as this player sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomView {
    /// The host's invitation, until a guest has joined.
    pub invite: Option<Invite>,
    /// Why the last guest who tried did not get in. The host still waits.
    pub refused: Option<RoomProblem>,
    /// This player's ports.
    pub ports: [bool; gamepad::PORTS],
    pub delay: u32,
    /// The game stands still until the other player's controllers arrive.
    pub waiting: bool,
    /// The other player is gone. Its controllers rest and the game goes on.
    pub departed: Option<Reason>,
}

pub(super) struct Request {
    pub(super) plan: RoomPlan,
    /// Always, except in tests on computers without Vulkan.
    pub(super) rendered: bool,
}

/// The machine this player brings to a room.
struct Machine {
    session: CartridgeSession,
    #[cfg(feature = "native-cpu")]
    native: pinch64_core::NativeCpu,
    cartridge: Cartridge,
    hardware: LaunchHardware,
    rendered: bool,
}

impl Machine {
    fn boot(image: CartridgeImage, rendered: bool) -> Result<Self, Problem> {
        let cartridge = Cartridge::of(&image);
        let hardware = LaunchHardware::for_play(&image, None, false).hardware;
        let mut session =
            CartridgeSession::boot_with_accessory(image.bytes().to_vec(), None, hardware, None)
                .map_err(|error| {
                    report_error!("open game: {error}");
                    Problem::Boot
                })?;
        if rendered {
            // Both players name this scale in the contract.
            let renderer =
                Renderer::scaled(RdpDevice::Own, hardware.expansion_pak, RenderScale::Native)
                    .map_err(|error| {
                        report_error!("start renderer: {error}");
                        Problem::Renderer
                    })?;
            if !session.attach_renderer(renderer) {
                return Err(Problem::Renderer);
            }
        }
        Ok(Self {
            session,
            #[cfg(feature = "native-cpu")]
            native: pinch64_core::NativeCpu::default(),
            cartridge,
            hardware,
            rendered,
        })
    }

    fn contract(&self, connected: [bool; gamepad::PORTS], delay: u32) -> Contract {
        let program: String = self
            .session
            .cartridge_sha256()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let start = Boot::Boot {
            expansion_pak: self.hardware.expansion_pak,
            eeprom_mode: self.hardware.eeprom_mode,
            save: None,
            clock: self
                .session
                .cartridge_clock()
                .map(|clock| Boot::clock_blocks(&clock)),
            pak: None,
            ports: Default::default(),
        };
        let renderer = renderer_build().filter(|_| self.rendered);
        Contract::new(&ContractParts {
            core: &pinch64_core::snapshot_schema(),
            host: &host_build(),
            render: match renderer {
                Some(_) => Render::Scale(1),
                None => Render::Off,
            },
            renderer: renderer.as_ref(),
            native_cpu: cfg!(feature = "native-cpu"),
            native_rsp: self.session.native_rsp(),
            cartridge: self.cartridge,
            program: &program,
            patches: &[],
            start: &start,
            connected,
            timeline: Timeline::Delay(delay),
        })
    }

    fn run(&mut self, ports: Ports) -> CartridgeField {
        #[cfg(feature = "native-cpu")]
        return self
            .session
            .run_native_field_with_ports(ports, &mut self.native);
        #[cfg(not(feature = "native-cpu"))]
        self.session.run_field_with_ports(ports)
    }
}

/// Meet the other player. `Err(Problem::None)` if this one gave up.
fn meet(
    exchange: &Exchange,
    wake: &Wake,
    machine: &Machine,
    plan: RoomPlan,
) -> Result<(Room, RoomView), Problem> {
    let stopped = || exchange.cancel_open.load(Ordering::Relaxed);
    let show = |view: &RoomView| {
        exchange.output.lock().unwrap().room = Some(view.clone());
        wake();
    };
    match plan {
        RoomPlan::Host {
            address,
            ports,
            delay,
        } => {
            let guest = ports.map(|seat| seat == RoomSeat::Guest);
            let connected = ports.map(|seat| seat != RoomSeat::Empty);
            let contract = machine.contract(connected, delay);
            let mut host = Offer::new(contract, guest)
                .and_then(|offer| Host::open(address, offer))
                .map_err(|error| problem(&error))?;
            let mut view = RoomView {
                invite: Some(host.invite(address.ip())),
                ports: ports.map(|seat| seat == RoomSeat::Host),
                delay,
                ..RoomView::default()
            };
            show(&view);
            loop {
                if stopped() {
                    return Err(Problem::None);
                }
                match host.wait(LOOK).map_err(|error| problem(&error))? {
                    Arrival::Nobody => {}
                    Arrival::Refused(error) => {
                        report_error!("room: {error}");
                        view.refused = Some((&error).into());
                        show(&view);
                    }
                    Arrival::Joined(room) => {
                        view.invite = None;
                        view.refused = None;
                        return Ok((room, view));
                    }
                }
            }
        }
        RoomPlan::Join(invite) => {
            show(&RoomView::default());
            let guest = Guest::join_unless(&invite, JOIN_WAIT, stopped)
                .map_err(|error| problem(&error))?
                .ok_or(Problem::None)?;
            let offer = guest.offer();
            let view = RoomView {
                ports: offer.guest_ports(),
                delay: offer.delay(),
                ..RoomView::default()
            };
            let contract = machine.contract(offer.connected(), offer.delay());
            let room = guest.accept(&contract).map_err(|error| problem(&error))?;
            Ok((room, view))
        }
    }
}

/// This player's controllers on its ports, in order.
fn seated(own: Ports, ports: [bool; gamepad::PORTS]) -> [ControllerState; gamepad::PORTS] {
    let mut own = own.into_iter();
    ports.map(|ours| {
        if ours {
            own.next().flatten().unwrap_or_default()
        } else {
            ControllerState::default()
        }
    })
}

/// Set up a room and play in it until this player ends it.
pub(super) fn play(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    image: CartridgeImage,
    request: Request,
) -> Result<(), Problem> {
    if exchange.cancel_open.load(Ordering::Relaxed) {
        return Err(Problem::None);
    }
    let mut machine = Machine::boot(image, request.rendered)?;
    let (mut room, view) = meet(exchange, wake, &machine, request.plan)?;
    let ours = view.ports;
    {
        let mut output = exchange.output.lock().unwrap();
        if exchange.cancel_open.load(Ordering::Relaxed) {
            return Err(Problem::None);
        }
        let session = &machine.session;
        let seats = ours.iter().filter(|&&ours| ours).count();
        *output = Output {
            phase: Phase::Playing,
            save_digest: session.cartridge_sha256(),
            source_digest: session.cartridge_sha256(),
            vulkan: VulkanDevice::attached(session),
            native_rsp: Some(session.native_rsp()),
            expansion_active: session.hardware().expansion_pak,
            active_presence: std::array::from_fn(|controller| {
                if controller < seats {
                    Presence::Connected
                } else {
                    Presence::Empty
                }
            }),
            input_digest: wanted_input_digest(),
            room: Some(view),
            ..Output::default()
        };
        exchange.audio.begin_session();
    }
    wake();
    let mut run = Run {
        pacer: Pacer::new(60.0),
        mixer: Mixer::default(),
        repaying: false,
    };
    let mut deadline = Instant::now();
    loop {
        match requests.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Only an end is ever sent to a room.
            Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        match run.step(exchange, requests, wake, &mut machine, &mut room, ours) {
            Step::Next(at) => deadline = at,
            Step::Ended => break,
            Step::Halted => {
                room.leave();
                // The picture stays until this player ends the game.
                let _ = requests.recv();
                return Ok(());
            }
        }
    }
    run.mixer.clear(&exchange.audio);
    room.leave();
    Ok(())
}

enum Step {
    Next(Instant),
    /// This player ended the game while the other one was awaited.
    Ended,
    Halted,
}

struct Run {
    pacer: Pacer,
    mixer: Mixer,
    /// See `Active::repaying`.
    repaying: bool,
}

impl Run {
    /// Run one request in real time.
    fn step(
        &mut self,
        exchange: &Exchange,
        requests: &Receiver<Action>,
        wake: &Wake,
        machine: &mut Machine,
        room: &mut Room,
        ours: [bool; gamepad::PORTS],
    ) -> Step {
        self.mixer.health.low_at_step_start += u64::from(exchange.audio.low_reserve());
        let (input, _) = exchange.input.lock().unwrap().pickup();
        room.submit(seated(
            input.gameplay([Presence::Connected; gamepad::PORTS]),
            ours,
        ));
        let ports = match room.take(Duration::ZERO) {
            Some(ports) => ports,
            None => {
                let Some(ports) = await_other(exchange, requests, wake, room) else {
                    return Step::Ended;
                };
                // This machine is ahead of the other one by the time it
                // waited. Go on from here instead of repaying that time,
                // which would only end in the next wait.
                self.pacer = Pacer::new(60.0);
                self.repaying = false;
                ports
            }
        };
        let start = Instant::now();
        let before = machine.session.machine().observe_cpu().time.ticks();
        let outcome = machine.run(ports);
        let ticks = machine.session.machine().observe_cpu().time.ticks();
        let batches = machine.session.take_audio();
        let halted = matches!(outcome, CartridgeField::Halted(_));
        if halted {
            self.mixer.clear(&exchange.audio);
        } else {
            if std::mem::take(&mut self.repaying) {
                exchange.audio.cap_backlog();
            }
            self.mixer.deliver(&exchange.audio, &batches);
        }
        let field = outcome == CartridgeField::Field;
        let frame = field.then(|| Frame::take(&mut machine.session));
        let end = Instant::now();
        let decision = self.pacer.advance_at(pace_for(ticks - before), end);
        self.repaying = !decision.late.is_zero() && !decision.rebased;
        {
            let mut output = exchange.output.lock().unwrap();
            output.guest_ticks = ticks;
            output.audio_health = self.mixer.health;
            output.pacing_health.step(decision, end - start);
            if let Some(digest) = &mut output.input_digest {
                digest.record(&ports);
            }
            #[cfg(test)]
            {
                // Hashing the whole machine takes a debug build far longer
                // than running the request.
                let due = output.room_trace.len() % 16 == 15;
                let state = due.then(|| machine.session.machine().state_digest());
                output.room_trace.push((ports, state));
            }
            if let Some(view) = &mut output.room {
                view.waiting = false;
                view.departed = room.departed();
            }
            if let CartridgeField::Halted(halt) = &outcome {
                report_error!("session stopped: {halt:?}");
                output.phase = Phase::Interrupted;
                output.problem = Problem::GameStopped;
            }
            if let Some(frame) = frame {
                output.fields += 1;
                output.pictured = true;
                output.frame = frame;
                output.frame_changed = true;
            }
        }
        if field || halted {
            wake();
        }
        if halted {
            Step::Halted
        } else {
            Step::Next(end + decision.delay)
        }
    }
}

/// Wait for the other player's controllers, or `None` once this player ends
/// the game. A player who leaves or is lost ends the wait: its controllers
/// then rest.
fn await_other(
    exchange: &Exchange,
    requests: &Receiver<Action>,
    wake: &Wake,
    room: &mut Room,
) -> Option<Ports> {
    let since = Instant::now();
    let mut told = false;
    loop {
        if let Some(ports) = room.take(LOOK) {
            return Some(ports);
        }
        if !matches!(requests.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        if !told && since.elapsed() >= NOTICED_WAIT {
            told = true;
            if let Some(view) = &mut exchange.output.lock().unwrap().room {
                view.waiting = true;
            }
            wake();
        }
    }
}
