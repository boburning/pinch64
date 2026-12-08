// SPDX-License-Identifier: GPL-3.0-or-later

//! Normal cartridge boot through the shared machine.
//!
//! The core authenticates the image, selects its destination and save board, and
//! runs the guest's own IPL3. This session asks it for one VI field at a time,
//! delivers controller input, drains guest PCM and exposes the committed save
//! bytes for the adapter to persist. With the `rdp` feature a [`Renderer`]
//! renders guest RDP submissions and scans out each field; without one, a guest
//! that draws through the RDP stops with the core's explicit unsupported exit.

use pinch64_core::{
    AudioBatch, CartridgeImage, CartridgeImageError, ControllerState, ExecutionExit, Ipl3BootError,
    Machine, Snapshot,
};

#[cfg(feature = "rdp")]
use crate::render::{RenderError, Renderer};

/// Retirement limit for one field request. It exceeds the longest standard
/// field (PAL, about 1.89 million nominal ticks), so an active VI always
/// reaches its next field first. A blank VI ends the request here instead.
pub const CARTRIDGE_FIELD_BUDGET: u64 = 2_000_000;

/// Why a cartridge did not start.
#[derive(Debug)]
pub enum CartridgeLoadError {
    Image(CartridgeImageError),
    Boot(Ipl3BootError),
}

impl std::fmt::Display for CartridgeLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Image(error) => write!(formatter, "cartridge image: {error}"),
            Self::Boot(error) => write!(formatter, "cartridge boot: {error}"),
        }
    }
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
    /// The renderer could not produce a submission's effects or a field's image.
    #[cfg(feature = "rdp")]
    Render(RenderError),
}

/// One booted cartridge and its instance-owned machine.
pub struct CartridgeSession {
    image: Vec<u8>,
    cartridge_sha256: [u8; 32],
    machine: Machine,
    halted: Option<Halt>,
    #[cfg(feature = "rdp")]
    renderer: Option<Renderer>,
}

impl CartridgeSession {
    /// Authenticate and cold-boot `image`. `save` restores committed bytes for the
    /// save board the image declares, and must match its capacity exactly.
    pub fn boot(image: Vec<u8>, save: Option<Box<[u8]>>) -> Result<Self, CartridgeLoadError> {
        let cartridge =
            CartridgeImage::from_bytes(image.clone()).map_err(CartridgeLoadError::Image)?;
        // The identity covers the normalized bytes, so byte-swapped dumps match.
        let cartridge_sha256 = cartridge.sha256();
        let machine = Self::start(cartridge, save)?;
        Ok(Self {
            image,
            cartridge_sha256,
            machine,
            halted: None,
            #[cfg(feature = "rdp")]
            renderer: None,
        })
    }

    fn start(
        cartridge: CartridgeImage,
        save: Option<Box<[u8]>>,
    ) -> Result<Machine, CartridgeLoadError> {
        match save {
            Some(contents) => Machine::start_cartridge_ipl3_with_save(cartridge, contents),
            None => Machine::start_cartridge_ipl3(cartridge),
        }
        .map_err(CartridgeLoadError::Boot)
    }

    /// Cold-boot the same image again, keeping the committed save bytes, as a
    /// console reset keeps the cartridge's save. A renderer stays attached.
    pub fn reset(&mut self) {
        let save = self.save().map(Box::from);
        // The image booted once with this save layout, so it boots again.
        let cartridge = CartridgeImage::from_bytes(self.image.clone()).expect("a loaded image");
        self.machine = Self::start(cartridge, save).expect("a booted image boots again");
        self.halted = None;
        #[cfg(feature = "rdp")]
        if self.renderer.is_some() {
            assert!(self.machine.set_rdp_output(pinch64_core::RdpOutput::Host));
        }
    }

    /// Canonical SHA-256 of the cartridge, independent of the dump's byte order.
    pub fn cartridge_sha256(&self) -> [u8; 32] {
        self.cartridge_sha256
    }

    /// Hold `input` on controller port 1 and run to the next VI field start.
    ///
    /// Exceptions the guest handles and RDP submissions are serviced inside the
    /// request; any other stop halts the session.
    pub fn run_field(&mut self, input: ControllerState) -> CartridgeField {
        if let Some(halt) = &self.halted {
            return CartridgeField::Halted(halt.clone());
        }
        // Every request ends at a finished tick, where input is accepted.
        assert!(self.machine.set_controller(input));
        let mut remaining = CARTRIDGE_FIELD_BUDGET;
        loop {
            let report = self
                .machine
                .run_to_field(remaining)
                .expect("the cartridge profile has a VI");
            remaining -= report.retired;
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
                | ExecutionExit::TlbFaultDelivered { .. } => continue,
                ExecutionExit::BudgetExhausted => return CartridgeField::NoField,
                #[cfg(feature = "rdp")]
                ExecutionExit::RdpOutputPending => {
                    let renderer = self
                        .renderer
                        .as_mut()
                        .expect("only an attached renderer selects host RDP output");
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
            && let Err(error) = renderer.scan_out(&self.machine)
        {
            return self.halt(Halt::Render(error));
        }
        CartridgeField::Field
    }

    fn halt(&mut self, halt: Halt) -> CartridgeField {
        self.halted = Some(halt.clone());
        CartridgeField::Halted(halt)
    }

    /// Drain the guest PCM produced so far. Guest state is unchanged.
    pub fn take_audio(&mut self) -> Option<AudioBatch> {
        self.machine.take_audio()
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

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// In-memory state for this session. `None` while a renderer is attached:
    /// renderer-held RDP state is not part of the machine snapshot yet.
    pub fn snapshot(&self) -> Option<Snapshot> {
        #[cfg(feature = "rdp")]
        if self.renderer.is_some() {
            return None;
        }
        Some(self.machine.snapshot())
    }

    /// Restore a [`Self::snapshot`] of this session, clearing a halt.
    pub fn restore(&mut self, snapshot: &Snapshot) {
        #[cfg(feature = "rdp")]
        assert!(
            self.renderer.is_none(),
            "a session with a renderer has no snapshots"
        );
        self.machine.restore(snapshot);
        self.halted = None;
    }
}

#[cfg(feature = "rdp")]
impl CartridgeSession {
    /// Attach a renderer before the guest first uses the RDP. Submissions then
    /// wait for its RDRAM effects, and each field start is scanned out. Returns
    /// `false`, dropping the renderer, if one is attached or the RDP is in use.
    pub fn attach_renderer(&mut self, renderer: Renderer) -> bool {
        if self.renderer.is_some() || !self.machine.set_rdp_output(pinch64_core::RdpOutput::Host) {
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
