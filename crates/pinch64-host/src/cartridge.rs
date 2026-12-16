// SPDX-License-Identifier: GPL-3.0-or-later

//! Normal cartridge boot through the shared machine.
//!
//! The core authenticates the image, selects its destination and save board,
//! and runs the guest's own IPL3. This session asks it for one VI field at a
//! time, delivers controller input, drains guest PCM and exposes the committed
//! save bytes, and those of each port's Controller Pak, for the adapter to
//! persist. With the `rdp` feature a [`Renderer`] renders guest RDP submissions
//! and scans out each field; without one, a guest that draws through the RDP
//! stops with the core's explicit unsupported exit.

use pinch64_core::{
    AudioBatch, CONTROLLER_PAK_BYTES, CartridgeImage, CartridgeImageError, ControllerState,
    ExecutionExit, ExpansionPakError, GameBoyCartridge, Ipl3BootError, IsViewerAttachError,
    IsViewerOutput, Machine, Snapshot,
};

/// The memory of one Controller Pak.
pub type ControllerPak = Box<[u8; CONTROLLER_PAK_BYTES]>;

/// An accessory in the Pak slot of a controller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Accessory {
    /// A Controller Pak with these committed contents.
    ControllerPak(ControllerPak),
    /// A Rumble Pak, its motor stopped at power-on.
    RumblePak,
    /// A Transfer Pak, unpowered, with this Game Boy cartridge or none. The
    /// cartridge keeps its battery-backed RAM; its mapper starts at power-on
    /// and an MBC3 clock counts on from the insertion. A cartridge copied
    /// out of a session needs `GameBoyCartridge::settle_clock` at that
    /// session's time first, or its clock loses the time since its last
    /// update; resets do this themselves.
    TransferPak(Option<GameBoyCartridge>),
}

impl From<Accessory> for pinch64_core::Accessory {
    fn from(accessory: Accessory) -> Self {
        match accessory {
            Accessory::ControllerPak(pak) => Self::ControllerPak(pak),
            Accessory::RumblePak => Self::RumblePak,
            Accessory::TransferPak(game_boy) => Self::TransferPak(game_boy),
        }
    }
}

#[cfg(feature = "rdp")]
use crate::render::{RenderError, Renderer};

/// Nominal guest ticks per second: one tick per cycle of the nominal
/// 93.75 MHz CPU clock. A retirement takes one tick and a memory stall adds
/// more. Adapters pace host output by it.
pub const GUEST_TICKS_PER_SECOND: u64 = pinch64_core::GUEST_TICKS_PER_SECOND;

/// Retirement limit for one field request. It exceeds the longest standard
/// field (PAL, about 1.89 million nominal ticks), and a field never holds
/// more retirements than ticks, so an active VI always reaches its next field
/// first. A blank VI ends the request here instead.
pub const CARTRIDGE_FIELD_BUDGET: u64 = 2_000_000;

/// Why a cartridge did not start.
#[derive(Debug)]
pub enum CartridgeLoadError {
    Image(CartridgeImageError),
    Boot(Ipl3BootError),
    ExpansionPak(ExpansionPakError),
    IsViewer(IsViewerAttachError),
}

impl std::fmt::Display for CartridgeLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Image(error) => write!(formatter, "cartridge image: {error}"),
            Self::Boot(error) => write!(formatter, "cartridge boot: {error}"),
            Self::ExpansionPak(error) => write!(formatter, "Expansion Pak: {error}"),
            Self::IsViewer(error) => write!(formatter, "IS-Viewer: {error}"),
        }
    }
}

/// Console hardware chosen at launch, beyond what the cartridge declares.
/// A reset keeps the same choices.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LaunchHardware {
    /// Four 2 MiB RDRAM devices (8 MiB) instead of two.
    pub expansion_pak: bool,
    /// An IS-Viewer 64 development board whose text the host drains.
    pub is_viewer: bool,
}

impl std::error::Error for CartridgeLoadError {}

/// How one field request ended.
#[derive(Debug, Eq, PartialEq)]
pub enum CartridgeField {
    /// A VI field started. RDRAM and the VI registers are as its scanout reads them.
    Field,
    /// The request's budget ended without a field start, as while the VI is blank.
    NoField,
    /// The guest stopped. The session stays halted until reset.
    Halted(Halt),
}

/// Why a session stopped.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Halt {
    /// The machine stopped at something the guest cannot handle, such as an
    /// unsupported instruction or device access.
    Machine(ExecutionExit),
    /// The guest took this exception again without retiring an instruction,
    /// leaving the machine state unchanged. The core charges no time for
    /// exception entry, so it can never progress.
    Stalled(ExecutionExit),
    /// The renderer could not produce a submission's effects or a field's image.
    #[cfg(feature = "rdp")]
    Render(RenderError),
}

/// In-memory state of one cartridge session, taken at a finished tick
/// between field requests. It restores only into a session of the same
/// cartridge and launch hardware, with a renderer attached exactly when one
/// was attached at the snapshot.
#[derive(Clone)]
pub struct CartridgeSnapshot {
    cartridge_sha256: [u8; 32],
    hardware: LaunchHardware,
    /// Whether a renderer served the session: the machine's RDP output mode
    /// in the snapshot follows it.
    rendered: bool,
    machine: Snapshot,
}

/// Why a snapshot was not restored. The session is unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreError {
    /// The snapshot belongs to another cartridge image.
    OtherCartridge,
    /// The snapshot was taken with other launch hardware.
    OtherHardware,
    /// The snapshot was taken with a renderer attached and this session has
    /// none, or the reverse.
    OtherRenderer,
}

impl std::fmt::Debug for CartridgeSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Machine state is large and has no Debug form; the cartridge names it.
        formatter
            .debug_struct("CartridgeSnapshot")
            .field("cartridge_sha256", &self.cartridge_sha256)
            .field("hardware", &self.hardware)
            .field("rendered", &self.rendered)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::OtherCartridge => "the state belongs to another cartridge",
            Self::OtherHardware => "the state was saved with other console hardware",
            Self::OtherRenderer => {
                "the state was saved with the RDP renderer attached in one session and not the other"
            }
        })
    }
}

impl std::error::Error for RestoreError {}

/// One booted cartridge and its instance-owned machine.
pub struct CartridgeSession {
    image: Vec<u8>,
    cartridge_sha256: [u8; 32],
    hardware: LaunchHardware,
    machine: Machine,
    halted: Option<Halt>,
    #[cfg(feature = "rdp")]
    renderer: Option<Renderer>,
    #[cfg(feature = "rdp-publication-probe")]
    rdp_publication_probe: Option<RdpPublicationStats>,
}

#[cfg(feature = "rdp-publication-probe")]
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct RdpPublicationStats {
    pub publications: u64,
    pub bursts: std::collections::BTreeMap<pinch64_core::RdpPublicationProbe, u64>,
    pub stall_ticks: u64,
    pub bursts_with_stall_ticks: u64,
    pub combined_with_stall_ticks: u64,
    pub dma_read_beats: u64,
    pub dma_write_beats: u64,
    pub joined_draws_after_dma: u64,
    pub tiles_after_dma:
        std::collections::BTreeMap<pinch64_core::RdpLoadTileSourceObservation, u64>,
    pub draws_after_dma: std::collections::BTreeMap<pinch64_core::RdpDrawSourceObservation, u64>,
    mode: pinch64_core::RdpPublicationMode,
}

impl CartridgeSession {
    /// Authenticate and cold-boot `image`. `save` restores committed bytes for the
    /// save board the image declares, and must match its capacity exactly.
    pub fn boot(image: Vec<u8>, save: Option<Box<[u8]>>) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, LaunchHardware::default(), None)
    }

    /// [`Self::boot`] with additional console hardware.
    pub fn boot_with_hardware(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, None)
    }

    /// [`Self::boot_with_hardware`] with a Controller Pak holding `pak` in
    /// port 1's controller. Its insertion is reported on the guest's first
    /// status request, and it stays inserted across resets.
    pub fn boot_with_controller_pak(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        pak: ControllerPak,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, Some(Accessory::ControllerPak(pak)))
    }

    /// [`Self::boot_with_hardware`] with `accessory`, if any, in port 1's
    /// controller. Its insertion is reported on the guest's first status
    /// request, and it stays inserted across resets.
    pub fn boot_with_accessory(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        Self::launch(image, save, hardware, accessory)
    }

    fn launch(
        image: Vec<u8>,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Self, CartridgeLoadError> {
        let cartridge =
            CartridgeImage::from_bytes(image.clone()).map_err(CartridgeLoadError::Image)?;
        // The identity covers the normalized bytes, so byte-swapped dumps match.
        let cartridge_sha256 = cartridge.sha256();
        let machine = Self::start(cartridge, save, hardware, accessory)?;
        Ok(Self {
            image,
            cartridge_sha256,
            hardware,
            machine,
            halted: None,
            #[cfg(feature = "rdp")]
            renderer: None,
            #[cfg(feature = "rdp-publication-probe")]
            rdp_publication_probe: None,
        })
    }

    fn start(
        cartridge: CartridgeImage,
        save: Option<Box<[u8]>>,
        hardware: LaunchHardware,
        accessory: Option<Accessory>,
    ) -> Result<Machine, CartridgeLoadError> {
        let mut machine = match (save, accessory) {
            (save, Some(Accessory::ControllerPak(pak))) => {
                Machine::start_cartridge_ipl3_with_controller_pak(cartridge, save, pak)
            }
            (save, Some(Accessory::RumblePak)) => {
                Machine::start_cartridge_ipl3_with_rumble_pak(cartridge, save)
            }
            (save, Some(Accessory::TransferPak(game_boy))) => {
                Machine::start_cartridge_ipl3_with_transfer_pak(cartridge, save, game_boy)
            }
            (Some(contents), None) => Machine::start_cartridge_ipl3_with_save(cartridge, contents),
            (None, None) => Machine::start_cartridge_ipl3(cartridge),
        }
        .map_err(CartridgeLoadError::Boot)?;
        if hardware.expansion_pak {
            machine
                .install_expansion_pak()
                .map_err(CartridgeLoadError::ExpansionPak)?;
        }
        if hardware.is_viewer {
            machine
                .attach_is_viewer()
                .map_err(CartridgeLoadError::IsViewer)?;
        }
        Ok(machine)
    }

    /// Cold-boot the same image again, keeping the committed save bytes, as a console
    /// reset keeps the cartridge's save, and each port's accessory: a Controller Pak with
    /// its contents, a Rumble Pak with its motor stopped, or an unpowered Transfer Pak
    /// with its Game Boy cartridge and that cartridge's RAM. An attached renderer
    /// stays attached with fresh RDP state and no frame; if that state cannot be
    /// created, the session halts with the error until the next reset.
    pub fn reset(&mut self) {
        let save = self.save().map(Box::from);
        let pak = self.pak_copy();
        // The image booted once with this save layout, so it boots again.
        self.cold_boot(save, pak)
            .expect("a booted image boots again");
    }

    /// Cold-boot the same image with `save` as the committed save bytes, as inserting
    /// the cartridge with another save would; reset otherwise, so a Controller Pak
    /// keeps its contents. A `save` the declared board does not accept (another size,
    /// or none declared) is refused and leaves the session unchanged.
    pub fn reset_with_save(&mut self, save: Box<[u8]>) -> Result<(), CartridgeLoadError> {
        let pak = self.pak_copy();
        self.cold_boot(Some(save), pak)
    }

    /// Cold-boot the same image with the committed save and a Controller Pak
    /// holding `pak` in port 1, as plugging another Pak in before power-on
    /// would; a session without a Pak gains one, and keeps it across resets.
    pub fn reset_with_controller_pak(&mut self, pak: ControllerPak) {
        self.reset_with_accessory(Some(Accessory::ControllerPak(pak)));
    }

    /// Cold-boot the same image with the committed save and `accessory`, if
    /// any, in port 1, as changing the Pak before power-on would. A Rumble
    /// Pak's motor starts stopped.
    pub fn reset_with_accessory(&mut self, accessory: Option<Accessory>) {
        let save = self.save().map(Box::from);
        // The image booted once with this save layout, and a Pak never
        // changes whether it boots.
        self.cold_boot(save, accessory)
            .expect("a booted image boots again");
    }

    /// Insert, replace or remove the accessory in the Pak slot of port 2, 3
    /// or 4 (`port` 1–3, as `Machine::set_extra_controller` numbers them),
    /// at the boundary between requests, as plugging a Pak into that
    /// controller would. The slot keeps its accessory while the port is
    /// empty and across resets; the accessory answers only through a
    /// connected controller, and reports its insertion on the next status
    /// request, and again after its controller is plugged in or out, which
    /// also stops a Rumble Pak's motor. Returns `false`, changing nothing,
    /// for another port or while a halted session's machine stopped inside
    /// an unfinished tick.
    pub fn set_extra_accessory(&mut self, port: usize, accessory: Option<Accessory>) -> bool {
        self.machine.set_extra_pak(port, accessory.map(Into::into))
    }

    /// Committed bytes of the Controller Pak in port 2, 3 or 4 (`port` 1–3),
    /// for the adapter to store. `None` without one.
    pub fn extra_controller_pak(&self, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.extra_controller_pak(port)
    }

    /// Whether the Rumble Pak in port 2, 3 or 4 (`port` 1–3) runs its motor,
    /// or `None` without one there. An adapter mirrors it as [`Self::rumble`].
    pub fn extra_rumble(&self, port: usize) -> Option<bool> {
        self.machine.extra_rumble_motor(port)
    }

    /// The accessories of ports 2–4, with their current contents.
    fn extra_copies(&self) -> [Option<Accessory>; 3] {
        std::array::from_fn(|index| {
            let port = index + 1;
            if let Some(pak) = self.extra_controller_pak(port) {
                return Some(Accessory::ControllerPak(Box::new(*pak)));
            }
            if let Some(game_boy) = self.extra_transfer_pak(port) {
                return Some(Accessory::TransferPak(self.settled(game_boy)));
            }
            self.extra_rumble(port).map(|_| Accessory::RumblePak)
        })
    }

    /// The Transfer Pak in port 2, 3 or 4 (`port` 1–3): `Some(None)` when
    /// empty, `Some(Some(cartridge))` with its Game Boy cartridge, and `None`
    /// without one. The adapter stores the cartridge's
    /// [`GameBoyCartridge::save`] and, for an MBC3 timer, its
    /// [`GameBoyCartridge::clock_at`] the machine's current time. Settle a copy's clock before inserting it
    /// again (see [`Accessory::TransferPak`]).
    pub fn extra_transfer_pak(&self, port: usize) -> Option<Option<&GameBoyCartridge>> {
        self.machine.extra_transfer_pak(port)
    }

    /// A copy of a mounted Game Boy cartridge whose timer has counted up
    /// to now, so a reset keeps the time it counted.
    fn settled(&self, game_boy: Option<&GameBoyCartridge>) -> Option<GameBoyCartridge> {
        let mut game_boy = game_boy?.clone();
        game_boy.settle_clock(self.machine.observe_cpu().time);
        Some(game_boy)
    }

    /// The accessory in port 1, with its current contents, for a reset.
    fn pak_copy(&self) -> Option<Accessory> {
        if let Some(pak) = self.controller_pak() {
            return Some(Accessory::ControllerPak(Box::new(*pak)));
        }
        if let Some(game_boy) = self.transfer_pak() {
            return Some(Accessory::TransferPak(self.settled(game_boy)));
        }
        self.rumble().map(|_| Accessory::RumblePak)
    }

    fn cold_boot(
        &mut self,
        save: Option<Box<[u8]>>,
        accessory: Option<Accessory>,
    ) -> Result<(), CartridgeLoadError> {
        let cartridge = CartridgeImage::from_bytes(self.image.clone()).expect("a loaded image");
        let extras = self.extra_copies();
        self.machine = Self::start(cartridge, save, self.hardware, accessory)?;
        // Ports 2–4 keep their accessories, freshly inserted as at power-on.
        for (port, accessory) in (1..).zip(extras) {
            if accessory.is_some() {
                assert!(self.set_extra_accessory(port, accessory));
            }
        }
        self.halted = None;
        #[cfg(feature = "rdp")]
        if let Some(renderer) = self.renderer.as_mut() {
            assert!(self.machine.set_rdp_output(pinch64_core::RdpOutput::Host));
            if let Err(error) = renderer.reset() {
                self.halted = Some(Halt::Render(error));
            }
        }
        Ok(())
    }

    /// Canonical SHA-256 of the cartridge, independent of the dump's byte order.
    pub fn cartridge_sha256(&self) -> [u8; 32] {
        self.cartridge_sha256
    }

    /// Hold `input` on controller port 1, leave ports 2–4 empty, and run to
    /// the next VI field start. Emptying a port unplugs its controller, so a
    /// caller that alternates this with [`Self::run_field_with_controllers`]
    /// power-cycles, each time, the Paks of the ports that call connects:
    /// they report insertion again, and a Rumble Pak's motor stops.
    ///
    /// Exceptions the guest handles and RDP submissions are serviced inside the
    /// request; any other stop halts the session.
    pub fn run_field(&mut self, input: ControllerState) -> CartridgeField {
        self.run_field_with_controllers(input, [None; 3])
    }

    /// Hold `input` on controller port 1 and `others` on ports 2–4, where
    /// `None` is an empty port, and run to the next VI field start as
    /// [`Self::run_field`] does. A controller plugged into an empty port
    /// starts with a centered origin; one that stays keeps its origin. A
    /// controller plugged in under a guest frame that sends its port a
    /// command a controller does not accept can halt the session, as
    /// `Machine::set_extra_controller` describes.
    pub fn run_field_with_controllers(
        &mut self,
        input: ControllerState,
        others: [Option<ControllerState>; 3],
    ) -> CartridgeField {
        self.run_field_with_cpu(
            input,
            others,
            Machine::run_to_field,
            #[cfg(feature = "rdp-publication-probe")]
            true,
        )
    }

    /// Run the ordinary cartridge field with a caller-owned native CPU engine.
    #[cfg(feature = "native-cpu")]
    pub fn run_native_field_with_controllers(
        &mut self,
        input: ControllerState,
        others: [Option<ControllerState>; 3],
        engine: &mut pinch64_core::NativeCpu,
    ) -> CartridgeField {
        self.run_field_with_cpu(
            input,
            others,
            |machine, budget| machine.run_native_to_vi_field(budget, engine),
            #[cfg(feature = "rdp-publication-probe")]
            false,
        )
    }

    fn run_field_with_cpu(
        &mut self,
        input: ControllerState,
        others: [Option<ControllerState>; 3],
        mut run: impl FnMut(&mut Machine, u64) -> Option<pinch64_core::RunReport>,
        #[cfg(feature = "rdp-publication-probe")] reference: bool,
    ) -> CartridgeField {
        if let Some(halt) = &self.halted {
            return CartridgeField::Halted(halt.clone());
        }
        // Every request ends at a finished tick, where input is accepted.
        assert!(self.machine.set_controller(input));
        for (port, other) in (1..).zip(others) {
            assert!(self.machine.set_extra_controller(port, other));
        }
        let mut remaining = CARTRIDGE_FIELD_BUDGET;
        // Consecutive deliveries that retired nothing, and the state the
        // latest of them left once there were two.
        let mut unretired = 0u32;
        let mut stalled_at = None;
        #[cfg(feature = "rdp-publication-probe")]
        let mut carried = 0;
        loop {
            let report = {
                #[cfg(feature = "rdp-publication-probe")]
                let report = {
                    let mut report = run(&mut self.machine, remaining - carried)
                        .expect("the cartridge profile has a VI");
                    report.retired += std::mem::take(&mut carried);
                    report
                };
                #[cfg(not(feature = "rdp-publication-probe"))]
                let report =
                    run(&mut self.machine, remaining).expect("the cartridge profile has a VI");
                report
            };
            // A delivery that retires nothing still counts against the
            // request, so the request ends even if the guest never retires.
            remaining = remaining.saturating_sub(report.retired.max(1));
            if report.retired > 0 {
                unretired = 0;
                stalled_at = None;
            }
            match report.exit {
                ExecutionExit::EventDue { .. } => return self.present(),
                // The guest's own exception handler runs next.
                ExecutionExit::InterruptDelivered
                | ExecutionExit::AddressErrorDelivered { .. }
                | ExecutionExit::WatchpointDelivered { .. }
                | ExecutionExit::ArithmeticOverflowDelivered
                | ExecutionExit::Cop0UnusableDelivered
                | ExecutionExit::Cop1UnusableDelivered
                | ExecutionExit::Cop2UnusableDelivered
                | ExecutionExit::FloatingPointExceptionDelivered
                | ExecutionExit::SoftwareExceptionDelivered { .. }
                | ExecutionExit::ReservedInstructionDelivered { .. }
                | ExecutionExit::TlbFaultDelivered { .. } => {
                    if report.retired > 0 {
                        continue;
                    }
                    // An interrupt at the start of a request, or a fault on a
                    // handler's first instruction, is ordinary. Only from the
                    // second in a row is the state compared: an unchanged
                    // state at unchanged time repeats forever.
                    unretired += 1;
                    if unretired >= 2 {
                        let digest = self.machine.state_digest();
                        if stalled_at == Some(digest) {
                            return self.halt(Halt::Stalled(report.exit));
                        }
                        stalled_at = Some(digest);
                    }
                }
                ExecutionExit::BudgetExhausted => return CartridgeField::NoField,
                #[cfg(feature = "rdp")]
                ExecutionExit::RdpOutputPending => {
                    let renderer = self
                        .renderer
                        .as_mut()
                        .expect("only an attached renderer selects host RDP output");
                    #[cfg(feature = "rdp-publication-probe")]
                    if reference && let Some(stats) = self.rdp_publication_probe.as_mut() {
                        stats.publications += 1;
                        let request = self
                            .machine
                            .probe_vi_request(remaining)
                            .expect("the cartridge profile has a VI");
                        match renderer.complete_with_probe(&mut self.machine, request, stats.mode) {
                            Ok(Some(progress)) => {
                                let probe = progress.outcome;
                                let stall_ticks = progress.stall_ticks;
                                stats.dma_read_beats += progress.dma_read_beats;
                                stats.dma_write_beats += progress.dma_write_beats;
                                if let Some(source) = progress.tile_after_dma {
                                    *stats.tiles_after_dma.entry(source).or_default() += 1;
                                }
                                if let Some(source) = progress.draw_after_dma {
                                    *stats.draws_after_dma.entry(source).or_default() += 1;
                                }
                                *stats.bursts.entry(probe).or_default() += 1;
                                stats.stall_ticks += stall_ticks;
                                stats.bursts_with_stall_ticks += u64::from(stall_ticks > 0);
                                if probe.joined() {
                                    stats.joined_draws_after_dma +=
                                        u64::from(progress.dma_write_beats != 0);
                                    let retired = probe.retired();
                                    // The ordinary path would return a second pending
                                    // output here, ending this request with these retirements.
                                    stats.combined_with_stall_ticks += u64::from(stall_ticks > 0);
                                    assert!(retired <= remaining);
                                    remaining = remaining.saturating_sub(retired.max(1));
                                    if retired > 0 {
                                        unretired = 0;
                                        stalled_at = None;
                                    }
                                } else {
                                    // A guard is an internal handoff. Let the next
                                    // ordinary report debit all those retirements once.
                                    carried = probe.retired();
                                }
                            }
                            Ok(None) => {}
                            Err(error) => return self.halt(Halt::Render(error)),
                        }
                        continue;
                    }
                    if let Err(error) = renderer.complete(&mut self.machine) {
                        return self.halt(Halt::Render(error));
                    }
                }
                exit => return self.halt(Halt::Machine(exit)),
            }
        }
    }

    fn present(&mut self) -> CartridgeField {
        #[cfg(feature = "rdp")]
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(error) = renderer.scan_out(&mut self.machine)
        {
            return self.halt(Halt::Render(error));
        }
        CartridgeField::Field
    }

    fn halt(&mut self, halt: Halt) -> CartridgeField {
        self.halted = Some(halt.clone());
        CartridgeField::Halted(halt)
    }

    /// Drain the guest PCM produced so far, oldest first: one batch per
    /// contiguous AI rate, so a game that changes its rate within a field
    /// yields two. Empty when the guest produced none. Guest state is
    /// unchanged.
    pub fn take_audio(&mut self) -> Vec<AudioBatch> {
        std::iter::from_fn(|| self.machine.take_audio()).collect()
    }

    /// Drain the IS-Viewer text sent so far. Empty without the board.
    pub fn take_is_viewer_output(&mut self) -> IsViewerOutput {
        self.machine.take_is_viewer_output()
    }

    /// The console hardware chosen at boot.
    pub fn hardware(&self) -> LaunchHardware {
        self.hardware
    }

    /// Committed bytes of the cartridge's save board, for the adapter to store.
    /// `None` when the image declares no supported save.
    pub fn save(&self) -> Option<&[u8]> {
        let machine = &self.machine;
        machine
            .cartridge_eeprom_bytes()
            .or_else(|| machine.cartridge_sram_bytes())
            .or_else(|| machine.cartridge_flashram().map(|bytes| bytes.as_slice()))
    }

    /// Committed bytes of the Controller Pak in port 1, for the adapter to
    /// store. `None` when the session has none.
    pub fn controller_pak(&self) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
        self.machine.cartridge_controller_pak()
    }

    /// Whether port 1's Rumble Pak motor runs, or `None` without a Rumble Pak.
    /// The guest sets it; an adapter mirrors it to the player's device and
    /// stops that device itself when play pauses or the session ends.
    pub fn rumble(&self) -> Option<bool> {
        self.machine.cartridge_rumble_motor()
    }

    /// The Transfer Pak in port 1, as [`Self::extra_transfer_pak`] reports
    /// one in ports 2–4.
    pub fn transfer_pak(&self) -> Option<Option<&GameBoyCartridge>> {
        self.machine.cartridge_transfer_pak()
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    fn renderer_attached(&self) -> bool {
        #[cfg(feature = "rdp")]
        {
            self.renderer.is_some()
        }
        #[cfg(not(feature = "rdp"))]
        {
            false
        }
    }

    /// In-memory state for this session. `None` while an RDP submission awaits
    /// the renderer, which only a session halted by a render error leaves:
    /// the machine's RDP state record is then ahead of its TMEM.
    pub fn snapshot(&self) -> Option<CartridgeSnapshot> {
        (!self.machine.rdp_output_pending()).then(|| CartridgeSnapshot {
            cartridge_sha256: self.cartridge_sha256,
            hardware: self.hardware,
            rendered: self.renderer_attached(),
            machine: self.machine.snapshot(),
        })
    }

    /// Restore a [`Self::snapshot`] of a session of the same cartridge and
    /// launch hardware, clearing a halt. An attached renderer is rebuilt from
    /// the machine's RDP state and forgets its frame until the next field
    /// start; if that fails, the session halts with the error until the next
    /// restore or reset.
    pub fn restore(&mut self, snapshot: &CartridgeSnapshot) -> Result<(), RestoreError> {
        if snapshot.cartridge_sha256 != self.cartridge_sha256 {
            return Err(RestoreError::OtherCartridge);
        }
        if snapshot.hardware != self.hardware {
            return Err(RestoreError::OtherHardware);
        }
        if snapshot.rendered != self.renderer_attached() {
            return Err(RestoreError::OtherRenderer);
        }
        self.machine.restore(&snapshot.machine);
        self.halted = None;
        #[cfg(feature = "rdp")]
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(error) = renderer.restore(&self.machine)
        {
            self.halted = Some(Halt::Render(error));
        }
        Ok(())
    }
}

#[cfg(feature = "rdp")]
impl CartridgeSession {
    #[cfg(feature = "rdp-publication-probe")]
    #[doc(hidden)]
    pub fn enable_rdp_publication_probe(&mut self, mode: pinch64_core::RdpPublicationMode) {
        self.rdp_publication_probe = Some(RdpPublicationStats {
            mode,
            ..RdpPublicationStats::default()
        });
    }

    #[cfg(feature = "rdp-publication-probe")]
    #[doc(hidden)]
    pub fn finish_rdp_publication_probe(&mut self) -> RdpPublicationStats {
        self.rdp_publication_probe
            .take()
            .expect("the probe is enabled")
    }

    #[cfg(feature = "rdp-publication-probe")]
    #[doc(hidden)]
    pub fn run_rdp_publication_case(
        &mut self,
        request: pinch64_core::RunRequest,
        mode: Option<pinch64_core::RdpPublicationMode>,
    ) -> Result<
        (
            pinch64_core::RunReport,
            Option<pinch64_core::RdpPublicationProbe>,
        ),
        RenderError,
    > {
        let renderer = self
            .renderer
            .as_mut()
            .expect("an attached renderer for the probe");
        let mut retired = 0;
        let mut observation = None;
        loop {
            let next = pinch64_core::RunRequest {
                instruction_budget: request.instruction_budget - retired,
                ..request
            };
            let mut report = self.machine.run(next);
            retired += report.retired;
            if report.exit != ExecutionExit::RdpOutputPending {
                report.retired = retired;
                return Ok((report, observation));
            }
            if let Some(mode) = mode.filter(|_| observation.is_none()) {
                let burst = pinch64_core::RunRequest {
                    instruction_budget: request.instruction_budget - retired,
                    ..request
                };
                observation = renderer
                    .complete_with_probe(&mut self.machine, burst, mode)
                    .inspect_err(|error| self.halted = Some(Halt::Render(error.clone())))?
                    .map(|progress| progress.outcome);
                if let Some(probe) = observation {
                    retired += probe.retired();
                }
            } else {
                renderer
                    .complete(&mut self.machine)
                    .inspect_err(|error| self.halted = Some(Halt::Render(error.clone())))?;
            }
        }
    }

    /// Attach a renderer before the guest first uses the RDP. Submissions then
    /// wait for its RDRAM effects, and each field start is scanned out. Returns
    /// `false`, dropping the renderer, if one is attached, the RDP is in use, or
    /// its RDRAM size does not match the session's Expansion Pak choice.
    pub fn attach_renderer(&mut self, renderer: Renderer) -> bool {
        let rdram_bytes = if self.hardware.expansion_pak {
            pinch64_rdp::RDRAM_EXPANDED_BYTES
        } else {
            pinch64_rdp::RDRAM_BASE_BYTES
        };
        if self.renderer.is_some()
            || renderer.rdram_bytes() != rdram_bytes
            || !self.machine.set_rdp_output(pinch64_core::RdpOutput::Host)
        {
            return false;
        }
        self.renderer = Some(renderer);
        true
    }

    /// The renderer's image of the latest field start, if any.
    pub fn frame(&self) -> Option<&pinch64_rdp::Scanout> {
        self.renderer.as_ref()?.frame()
    }
}
