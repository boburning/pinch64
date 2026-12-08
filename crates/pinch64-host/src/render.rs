// SPDX-License-Identifier: GPL-3.0-or-later

//! paraLLEl-RDP rendering and VI scanout for cartridge sessions.
//!
//! The machine stays canonical. At each RDP submission the renderer receives
//! RDRAM as the submitting store left it, draws the captured commands and
//! returns every changed byte before the guest continues. At each field start it
//! receives RDRAM and the VI registers and produces paraLLEl-RDP's scanout.
//! Hidden RDRAM travels with it: the renderer receives the machine's ninth bits
//! with RDRAM and returns every changed value. Both directions copy all of
//! RDRAM: slow but simple to verify. TMEM and pipeline state stay inside the
//! renderer and are not part of machine snapshots yet.

use pinch64_core::{Machine, RdpCompletionError, RdpHiddenWrite, RdpWrite};
use pinch64_rdp::{
    CommandError, RDRAM_BASE_BYTES, RDRAM_EXPANDED_BYTES, Rdp, RdpError, Scanout, ViRegister,
};

/// VI registers in address order, as `Machine::video_registers` reports them.
const VI_REGISTERS: [ViRegister; 14] = [
    ViRegister::Control,
    ViRegister::Origin,
    ViRegister::Width,
    ViRegister::VIntr,
    ViRegister::VCurrent,
    ViRegister::Burst,
    ViRegister::VTotal,
    ViRegister::HTotal,
    ViRegister::HTotalLeap,
    ViRegister::HVideo,
    ViRegister::VVideo,
    ViRegister::VBurst,
    ViRegister::XScale,
    ViRegister::YScale,
];

/// Why a submission or field could not be rendered. The session halts: the
/// guest must not continue past RDP effects that were not produced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RenderError {
    /// More commands arrived between drains than the core captures, so the
    /// submission's effects are unknown.
    IncompleteCapture,
    /// Some base RDRAM is not backed at this boundary.
    UnmappedRdram,
    /// The machine refused the renderer's writes.
    Completion(RdpCompletionError),
    /// paraLLEl-RDP rejected a command.
    Command(CommandError),
    Renderer(RdpError),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IncompleteCapture => formatter.write_str("RDP command capture overflowed"),
            Self::UnmappedRdram => formatter.write_str("RDRAM is not fully mapped"),
            Self::Completion(error) => write!(formatter, "RDP completion refused: {error:?}"),
            Self::Command(error) => write!(formatter, "RDP command rejected: {error:?}"),
            Self::Renderer(error) => write!(formatter, "paraLLEl-RDP: {error}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// A paraLLEl-RDP renderer serving one cartridge session.
pub struct Renderer {
    rdp: Rdp,
    before: Vec<u8>,
    after: Vec<u8>,
    hidden: Vec<u8>,
    frame: Option<Scanout>,
}

impl Renderer {
    /// Create a renderer for the base 4 MiB RDRAM on the first usable Vulkan device.
    pub fn new() -> Result<Self, RdpError> {
        Self::with_rdram_bytes(RDRAM_BASE_BYTES)
    }

    /// Create a renderer for the 8 MiB RDRAM of an Expansion Pak session.
    pub fn with_expansion_pak() -> Result<Self, RdpError> {
        Self::with_rdram_bytes(RDRAM_EXPANDED_BYTES)
    }

    fn with_rdram_bytes(bytes: usize) -> Result<Self, RdpError> {
        Ok(Self {
            rdp: Rdp::new(bytes)?,
            before: vec![0; bytes],
            after: vec![0; bytes],
            hidden: vec![0; bytes / 2],
            frame: None,
        })
    }

    pub(crate) fn rdram_bytes(&self) -> usize {
        self.before.len()
    }

    /// Replace the RDP state with a fresh instance and forget the frame, for a
    /// cold boot of the machine it serves.
    pub(crate) fn reset(&mut self) -> Result<(), RenderError> {
        self.frame = None;
        self.rdp = Rdp::new(self.rdram_bytes()).map_err(RenderError::Renderer)?;
        Ok(())
    }

    pub fn rdp(&self) -> &Rdp {
        &self.rdp
    }

    pub(crate) fn frame(&self) -> Option<&Scanout> {
        self.frame.as_ref()
    }

    fn load_rdram(&mut self, machine: &Machine) -> Result<(), RenderError> {
        if !machine.read_rdram_for_rdp(0, &mut self.before) {
            return Err(RenderError::UnmappedRdram);
        }
        self.rdp
            .rdram()
            .map_err(RenderError::Renderer)?
            .write(0, &self.before)
            .expect("renderer RDRAM has the machine's size");
        if !machine.read_hidden_rdram_for_rdp(0, &mut self.hidden) {
            return Err(RenderError::UnmappedRdram);
        }
        self.rdp
            .set_hidden_rdram(&self.hidden)
            .map_err(RenderError::Renderer)?;
        Ok(())
    }

    /// Render the pending submission and complete it with every changed byte.
    pub(crate) fn complete(&mut self, machine: &mut Machine) -> Result<(), RenderError> {
        let capture = machine
            .take_rdp_commands()
            .expect("a cartridge machine has the RDP command interface");
        if capture.incomplete {
            return Err(RenderError::IncompleteCapture);
        }
        self.load_rdram(machine)?;
        for command in &capture.commands {
            self.rdp.command(command).map_err(RenderError::Command)?;
        }
        self.rdp
            .rdram()
            .map_err(RenderError::Renderer)?
            .read(0, &mut self.after)
            .expect("renderer RDRAM has the machine's size");
        let mut hidden = self.rdp.hidden_rdram().map_err(RenderError::Renderer)?;
        // A halfword has two ninth bits, so only those are returned. paraLLEl-RDP's
        // I4 color store writes a whole byte value into the hidden buffer.
        for value in &mut hidden {
            *value &= 0b11;
        }
        let writes = changed_runs(&self.before, &self.after)
            .map(|range| RdpWrite {
                address: range.start as u32,
                bytes: &self.after[range],
            })
            .collect::<Vec<_>>();
        let hidden_writes = changed_runs(&self.hidden, &hidden)
            .map(|range| RdpHiddenWrite {
                address: 2 * range.start as u32,
                values: &hidden[range],
            })
            .collect::<Vec<_>>();
        machine
            .complete_rdp_with_hidden(&writes, &hidden_writes)
            .map_err(RenderError::Completion)
    }

    /// Scan out the field that just started.
    pub(crate) fn scan_out(&mut self, machine: &Machine) -> Result<(), RenderError> {
        self.load_rdram(machine)?;
        let registers = machine
            .video_registers()
            .expect("a cartridge machine has a VI");
        for (register, value) in VI_REGISTERS.into_iter().zip(registers) {
            self.rdp
                .set_vi_register(register, value)
                .map_err(RenderError::Renderer)?;
        }
        self.frame = Some(self.rdp.scanout().map_err(RenderError::Renderer)?);
        Ok(())
    }
}

/// The index ranges where `after` differs from `before`, in order.
fn changed_runs<'a>(
    before: &'a [u8],
    after: &'a [u8],
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    let mut index = 0;
    std::iter::from_fn(move || {
        while index < after.len() && before[index] == after[index] {
            index += 1;
        }
        let start = index;
        while index < after.len() && before[index] != after[index] {
            index += 1;
        }
        (start < index).then_some(start..index)
    })
}
