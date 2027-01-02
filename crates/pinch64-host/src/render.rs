// SPDX-License-Identifier: GPL-3.0-or-later

//! paraLLEl-RDP rendering and VI scanout for cartridge sessions.
//!
//! The machine stays canonical. At each RDP submission the renderer receives
//! RDRAM as the submitting store left it, draws the captured commands and
//! returns every changed byte before an operation can observe the output.
//! At each field start it receives RDRAM and the VI registers and produces
//! paraLLEl-RDP's scanout.
//! Hidden RDRAM travels with it: the renderer receives the machine's ninth bits
//! with RDRAM and returns every changed value.
//!
//! Neither direction transfers all of RDRAM each time. The renderer keeps a
//! mirror of both memories and checks the pages the machine reports as written
//! since the previous update. After a submission it reads back only the images
//! its commands can write ([`WriteTargets`]). It can return changed data in
//! one span per target when the gaps still match the machine. Debug builds
//! check that nothing else changed.
//! Only copying the machine's pages and publishing to it need the machine.
//! When a field start need not wait for its picture, a thread of the renderer
//! does the rest ([`Renderer::send_field`]).
//! Each completion returns TMEM to the machine, which also records the register
//! state. After a restore the renderer is rebuilt from that record
//! ([`Renderer::rebuild`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc;

use pinch64_core::{
    Machine, RDP_TMEM_BYTES, RdpCapture, RdpCompletion, RdpCompletionError, RdpDrawProgress,
    RdpDrawRegisters, RdpHiddenWrite, RdpStateRecord, RdpWrite,
};
use pinch64_rdp::{
    CommandError, CommandList, Continuation, PendingScanout, Processor, RDRAM_BASE_BYTES,
    RDRAM_EXPANDED_BYTES, Rdp, RdpDevice, RdpError, RenderScale, Scanout, ScanoutImage, ViRegister,
};

mod readback;

// Long fields can require thousands of separate GPU readbacks (#773).
// Reuse the two native contexts well before the reported allocation limit,
// without splitting a capture or making ordinary fields rotate per submission.
const PUBLICATIONS_PER_CONTEXT: usize = 256;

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
    /// A low-current target can hide a store that matches the filtered read.
    AmbiguousRdramWrite,
    /// The machine refused the renderer's writes.
    Completion(RdpCompletionError),
    /// paraLLEl-RDP rejected a command.
    Command(CommandError),
    Renderer(RdpError),
    /// The renderer was detached without a continuation to rebuild it.
    Detached,
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IncompleteCapture => formatter.write_str("RDP command capture overflowed"),
            Self::UnmappedRdram => formatter.write_str("RDRAM is not fully mapped"),
            Self::AmbiguousRdramWrite => {
                formatter.write_str("cannot determine RDP writes to low-current RDRAM")
            }
            Self::Completion(error) => write!(formatter, "RDP completion refused: {error:?}"),
            Self::Command(error) => write!(formatter, "RDP command rejected: {error:?}"),
            Self::Renderer(error) => write!(formatter, "paraLLEl-RDP: {error}"),
            Self::Detached => {
                formatter.write_str("the renderer was detached and cannot be rebuilt")
            }
        }
    }
}

impl std::error::Error for RenderError {}

/// Both sides of the memory that the machine and the renderer exchange, and
/// the renderer's register state that bounds what it writes. Whoever uses the
/// renderer has them.
struct Mirrors {
    /// What the renderer's RDRAM holds, in guest byte order, while `synced`.
    rdram: Vec<u8>,
    /// What the renderer's hidden RDRAM holds while `synced`: the machine's
    /// two-bit values.
    hidden: Vec<u8>,
    /// The machine's RDRAM at the latest sync, then the readback.
    scratch: Vec<u8>,
    /// The machine's hidden RDRAM at the latest sync, then the raw readback,
    /// then the two-bit values for publication.
    hidden_scratch: Vec<u8>,
    /// Whether `rdram` and `hidden` match the renderer, `scratch` and
    /// `hidden_scratch` match them, and the machine matches them outside the
    /// pages it has not yet reported as written. The incremental sync relies
    /// on all three. Cleared while an exchange that can fail midway is in progress.
    synced: bool,
    targets: WriteTargets,
    draws: Option<Box<crate::RdpDraws>>,
}

/// What the machine held at a field or submission, for [`Mirrors::upload`].
struct Upload {
    /// The pages to compare, or none if the renderer's contents are unknown.
    ranges: Option<Vec<Range<u32>>>,
    /// The machine's memory and hidden memory, read afresh.
    #[cfg(debug_assertions)]
    expected: (Vec<u8>, Vec<u8>),
}

/// What the renderer made of a capture, with `scratch` and `hidden_scratch`
/// holding its memory in the write targets.
struct Drawn {
    targets: Vec<Range<usize>>,
    /// Each target's [`changed_span`] within it.
    changes: Vec<Option<Range<usize>>>,
    /// As `changes`, for the targets' hidden values.
    hidden_changes: Vec<Option<Range<usize>>>,
    tmem: Box<[u8; RDP_TMEM_BYTES]>,
}

/// A capture that the machine has handed over but not got back.
enum Sent {
    /// Its write targets, to be read back by whoever needs them.
    Submitted(Vec<Range<usize>>),
    /// The renderer's thread draws it, reads them back and then returns the
    /// mirrors.
    Thread(mpsc::Receiver<(Box<Mirrors>, Result<Drawn, RenderError>)>),
    /// The thread is done.
    Drawn(Result<Drawn, RenderError>),
}

/// A paraLLEl-RDP renderer serving one cartridge session.
pub struct Renderer {
    rdp: Rdp,
    rdram_bytes: usize,
    /// At home unless the renderer's thread has them.
    mirrors: Option<Box<Mirrors>>,
    /// Whether the mirrors have `draws`.
    counts_draws: bool,
    frame: Option<Scanout>,
    /// The latest field's picture instead of `frame`, while `pend_pictures`.
    pending: Option<PendingScanout>,
    pend_pictures: bool,
    /// The commands that the renderer draws while the guest runs
    /// ([`Machine::send_rdp_output`]).
    sent: Option<Sent>,
    /// Make the renderer's thread fail at the next field it gets.
    #[cfg(test)]
    refuse_field: bool,
    readback: readback::Readback,
    /// Where this renderer runs, so a replacement can run there too. On a
    /// frontend's device each field start is scanned out to an image there
    /// ([`Self::deliver_image`]) instead of `frame`.
    device: RdpDevice,
    /// The latest undelivered scanout image on a frontend's device.
    image: Option<ScanoutImage>,
    /// An image was delivered, which the frontend may still draw.
    delivered: bool,
    /// Host resource lifetime only. Independent of optional draw diagnostics.
    publications_in_context: usize,
    /// Let submissions stay unpublished until the guest could observe them
    /// ([`Machine::set_rdp_deferral`]). `PINCH64_RDP_DEFER=0` publishes each
    /// submission at once, for comparison.
    defer: bool,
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

    /// Create a renderer on `device`, for 8 MiB RDRAM with the Expansion
    /// Pak and 4 MiB otherwise. On a frontend's device, field starts produce
    /// [`CartridgeSession::deliver_image`](crate::CartridgeSession::deliver_image)
    /// images rather than frames.
    pub fn on_device(device: RdpDevice, expansion_pak: bool) -> Result<Self, RdpError> {
        Self::scaled(device, expansion_pak, RenderScale::Native)
    }

    /// As [`Self::on_device`], scanning out at `scale`. Every renderer the
    /// session later builds in its place keeps this scale.
    pub fn scaled(
        device: RdpDevice,
        expansion_pak: bool,
        scale: RenderScale,
    ) -> Result<Self, RdpError> {
        let bytes = if expansion_pak {
            RDRAM_EXPANDED_BYTES
        } else {
            RDRAM_BASE_BYTES
        };
        Self::on_device_with_rdram_bytes(device, bytes, scale)
    }

    pub(crate) fn with_rdram_bytes(bytes: usize) -> Result<Self, RdpError> {
        Self::on_device_with_rdram_bytes(RdpDevice::Own, bytes, RenderScale::Native)
    }

    pub(crate) fn on_device_with_rdram_bytes(
        device: RdpDevice,
        bytes: usize,
        scale: RenderScale,
    ) -> Result<Self, RdpError> {
        Ok(Self::fresh(
            Rdp::scaled(bytes, &device, scale)?,
            device,
            bytes,
        ))
    }

    fn fresh(rdp: Rdp, device: RdpDevice, bytes: usize) -> Self {
        Self {
            rdp,
            rdram_bytes: bytes,
            mirrors: Some(Box::new(Mirrors::new(bytes))),
            counts_draws: false,
            frame: None,
            pending: None,
            pend_pictures: false,
            sent: None,
            #[cfg(test)]
            refuse_field: false,
            readback: readback::Readback::default(),
            device,
            image: None,
            delivered: false,
            publications_in_context: 0,
            defer: std::env::var_os("PINCH64_RDP_DEFER").is_none_or(|value| value != "0"),
        }
    }

    /// See [`CartridgeSession::prepare_pipelines`](crate::CartridgeSession::prepare_pipelines).
    pub(crate) fn prepare_pipelines(&mut self) {
        // The renderer compiles whatever is missing when it needs it.
        let _ = self.rdp.prepare_pipelines();
    }

    /// Leak this renderer, whose frontend may already have destroyed the
    /// device. Only its compiler thread ends.
    pub fn abandon(mut self) {
        self.rdp.stop_compiler();
        std::mem::forget(self);
    }

    /// Start a fresh submitted-draw count for this renderer. Rebuilding
    /// the renderer discards diagnostics along with the old instance.
    pub fn enable_draw_counts(&mut self) {
        self.counts_draws = true;
        self.mirrors().draws = Some(Box::default());
    }

    pub(crate) fn take_draw_counts(&mut self) -> Option<crate::RdpDraws> {
        // Asking must not wait for the renderer's thread unless it counts.
        if !self.counts_draws {
            return None;
        }
        self.mirrors().draws.as_deref_mut().map(std::mem::take)
    }

    pub(crate) fn rdram_bytes(&self) -> usize {
        self.rdram_bytes
    }

    /// Build a renderer from a machine's RDP record, without a previous
    /// frame. The caller must retire the previous Vulkan instance first.
    ///
    /// A fresh renderer holds zero TMEM (`CommandProcessor` clears it). Other
    /// TMEM arrives through one 16-bit Load Block of 2048 texels with `dxt` 0
    /// into tile 0, which copies RDRAM to TMEM unchanged, from the renderer's
    /// own RDRAM before the next sync replaces that with the machine's. Then
    /// the recorded state commands replay in order and overwrite the two
    /// registers the upload set:
    /// - The texture image. TMEM can only be nonzero after a Set Texture
    ///   Image, because paraLLEl-RDP refuses loads from its 4-bit power-on
    ///   image, so the record holds one. With zero TMEM nothing is uploaded,
    ///   so that power-on image stays where the guest never replaced it.
    /// - Tile 0's size, which the load sets: the record's, or the power-on
    ///   zeros from a Set Tile Size after the load.
    ///
    /// Tile 0's settings stay as the fresh renderer has them, paraLLEl-RDP's
    /// power-on tile (RGBA 16-bit at TMEM 0, no clamp flags), which suits the
    /// load; the replay then sets them if the guest did. No Set Tile produces
    /// that power-on tile.
    ///
    /// Debug builds compare the rebuilt TMEM with the record.
    pub(crate) fn rebuild(
        device: &RdpDevice,
        rdram_bytes: usize,
        scale: RenderScale,
        state: RdpStateRecord<'_>,
        continuation: Continuation,
    ) -> Result<Self, RenderError> {
        Self::rebuild_after(None, device, rdram_bytes, scale, state, continuation)
    }

    pub(crate) fn rebuild_after(
        retired: Option<Self>,
        device: &RdpDevice,
        rdram_bytes: usize,
        scale: RenderScale,
        state: RdpStateRecord<'_>,
        continuation: Continuation,
    ) -> Result<Self, RenderError> {
        // The session changes devices only while it has no renderer.
        let retired = retired.filter(|previous| {
            previous.device.same_as(device)
                && previous.rdram_bytes() == rdram_bytes
                && previous.rdp.scale() == scale
        });
        let mut renderer = if let Some(previous) = retired {
            // A frontend may still draw the image delivered last, which the
            // rebuilt device keeps.
            let delivered = previous.delivered;
            let rdp = previous.rdp.rebuild().map_err(RenderError::Renderer)?;
            let mut renderer = Self::fresh(rdp, device.clone(), rdram_bytes);
            renderer.delivered = delivered;
            renderer
        } else {
            Self::on_device_with_rdram_bytes(device.clone(), rdram_bytes, scale)
                .map_err(RenderError::Renderer)?
        };
        let mut upload = Vec::new();
        if state.tmem.iter().any(|&byte| byte != 0) {
            let mut access = renderer.rdp.rdram().map_err(RenderError::Renderer)?;
            access
                .write(0, &state.tmem[..])
                .expect("TMEM fits in RDRAM");
            access.finish().map_err(RenderError::Renderer)?;
            let size_recorded = state
                .commands
                .iter()
                .any(|[high, low]| high >> 24 & 0x3f == 0x32 && low >> 24 & 7 == 0);
            upload.push([0x3d10_0000, 0]); // Set Texture Image: RGBA 16-bit, width 1, at 0
            upload.push([0x3300_0000, 0x007f_f000]); // Load Block tile 0: texels 0..=2047, dxt 0
            if !size_recorded {
                upload.push([0x3200_0000, 0]); // Set Tile Size 0: power-on zeros
            }
        }
        for command in upload.iter().chain(&state.commands) {
            renderer.mirrors().targets.observe(command);
            renderer
                .rdp
                .command(command)
                .map_err(RenderError::Command)?;
        }
        renderer
            .rdp
            .set_continuation(continuation)
            .map_err(RenderError::Renderer)?;
        #[cfg(debug_assertions)]
        assert!(
            renderer.rdp.tmem().map_err(RenderError::Renderer)?[..] == state.tmem[..],
            "the rebuilt renderer does not hold the machine's TMEM"
        );
        Ok(renderer)
    }

    pub fn rdp(&self) -> &Rdp {
        &self.rdp
    }

    /// Choose whether scanouts add the VI's gamma dither noise where the
    /// guest asks for it ([`Rdp::set_vi_gamma_dither`]). On by default. This
    /// is display policy: guest state, guest time and the renderer's
    /// continuation are the same either way. Set it before attaching; every
    /// renderer the session later builds in this one's place keeps it.
    pub fn set_vi_gamma_dither(&mut self, enabled: bool) {
        self.rdp.set_vi_gamma_dither(enabled);
    }

    /// The device this renderer was created on.
    pub fn device(&self) -> &RdpDevice {
        &self.device
    }

    pub(crate) fn undelivered_image(&self) -> Option<ScanoutImage> {
        self.image
    }

    /// Hand the latest field start's image to the frontend; see
    /// [`Rdp::deliver_image`].
    pub(crate) fn deliver_image(&mut self) -> Option<ScanoutImage> {
        self.image.take()?;
        let image = self.rdp.deliver_image()?;
        self.delivered = true;
        Some(image)
    }

    /// Whether the frontend has received an image from this renderer.
    pub(crate) fn delivered(&self) -> bool {
        self.delivered
    }

    /// Whether this renderer lets the machine defer RDP output.
    pub(crate) fn defers(&self) -> bool {
        self.defer
    }

    pub(crate) fn frame(&self) -> Option<&Scanout> {
        self.frame.as_ref()
    }

    pub(crate) fn take_frame(&mut self) -> Option<Scanout> {
        self.frame
            .take()
            .or_else(|| self.pending.take()?.finish().ok())
    }

    pub(crate) fn take_pending_frame(&mut self) -> Option<PendingScanout> {
        self.pending
            .take()
            .or_else(|| self.frame.take().map(Into::into))
    }

    pub(crate) fn set_pending_pictures(&mut self, on: bool) {
        if self.pend_pictures != on {
            self.pend_pictures = on;
            // The other kind of scanout has no picture to repeat.
            self.readback.submitted();
        }
    }

    /// Whether [`Self::scan_out`] takes output that the machine still defers.
    pub(crate) fn sends_fields(&self) -> bool {
        self.pend_pictures || self.device.is_frontend()
    }

    pub(crate) fn retain_frame(&mut self, frame: Option<Scanout>) {
        self.frame = frame;
    }

    /// The mirrors, after any work on the renderer's thread.
    fn mirrors(&mut self) -> &mut Mirrors {
        if let Some(Sent::Thread(result)) = &self.sent {
            // A thread that panicked returns neither.
            let (mirrors, drawn) = result.recv().map_or(
                (None, Err(RenderError::Renderer(RdpError::Internal))),
                |(mirrors, drawn)| (Some(mirrors), drawn),
            );
            self.mirrors = mirrors;
            self.sent = Some(Sent::Drawn(drawn));
        }
        self.mirrors
            .get_or_insert_with(|| Box::new(Mirrors::new(self.rdram_bytes)))
    }

    /// The mirrors and the renderer they mirror.
    fn exchange(&mut self) -> Result<(&mut Mirrors, Processor<'_>), RenderError> {
        self.mirrors();
        let processor = self.rdp.processor().map_err(RenderError::Renderer)?;
        Ok((self.mirrors.as_deref_mut().expect("at home"), processor))
    }

    /// Make the renderer's RDRAM and hidden RDRAM equal to the machine's.
    /// Returns what [`Mirrors::take_memory`] says about the storage.
    fn sync(&mut self, machine: &mut Machine) -> Result<bool, RenderError> {
        // A sync outside scanout replaces the previous field's mirror.
        self.readback.submitted();
        let (mirrors, mut processor) = self.exchange()?;
        let (upload, filtered) = mirrors.take_memory(machine)?;
        mirrors.upload(&mut processor, &upload)?;
        Ok(filtered)
    }

    /// Publish the pending submission and a following draw if it can share the
    /// same readback while preserving the machine's memory dependencies.
    ///
    /// If [`Self::sends_fields`], a submission that is pending only until its
    /// commands are taken is sent instead, and published later.
    pub(crate) fn complete(
        &mut self,
        machine: &mut Machine,
        draw_budget: Option<u64>,
    ) -> Result<RdpDrawProgress, RenderError> {
        // The previous publication retired its GPU work and released all
        // mappings. Rotate before taking more commands so a failure leaves
        // the new submission pending. This never advances the VI. One call can
        // publish twice, what was sent and then later output.
        if self.publications_in_context >= PUBLICATIONS_PER_CONTEXT {
            self.rotate_frame_context()?;
        }
        self.publish_sent(machine)?;
        if !machine.rdp_output_pending() {
            return Ok(RdpDrawProgress::default());
        }
        if self.sends_fields()
            && let Some(capture) = machine.send_rdp_output()
        {
            // The guest only waits to change what the commands load.
            self.send_drawing(machine, capture)?;
            return Ok(RdpDrawProgress::default());
        }
        let capture = Self::take_capture(machine)?;
        let load_only = draw_budget.is_some() && capture.loads_only();
        let budget = draw_budget.filter(|&budget| {
            budget > 1 && (load_only || capture.draws_only()) && machine.can_extend_pending_draw()
        });
        let filtered = self.sync(machine)?;
        let mut targets = self.enqueue_capture(&capture)?;
        let mut progress = RdpDrawProgress::default();
        if let Some(budget) = budget.filter(|_| load_only || !targets.is_empty()) {
            // Keep the pass boundary. The first pass reads the synchronized
            // mirror even if guest DMA changes those bytes in the window.
            // Both passes complete behind the same host wait.
            self.rdp.flush_commands().map_err(RenderError::Renderer)?;
            let rdram = self.rdram_bytes;
            progress = machine.advance_pending_draw(budget, &targets, |registers, dirty| {
                draw_avoids_dirty_pages(registers, dirty, rdram, load_only)
            });
            if progress.joined {
                let next = Self::take_capture(machine)?;
                self.mirrors().targets.pending.extend(targets);
                targets = self.enqueue_capture(&next)?;
            }
        }
        // Unrelated DMA pages stay recorded for the next ordinary sync.
        self.publish(machine, targets, filtered)?;
        Ok(progress)
    }

    /// Publish what was sent earlier, after waiting for its drawing.
    pub(crate) fn publish_sent(&mut self, machine: &mut Machine) -> Result<(), RenderError> {
        self.mirrors();
        match self.sent.take() {
            None => Ok(()),
            Some(Sent::Submitted(targets)) => self.publish(machine, targets, false),
            Some(Sent::Drawn(drawn)) => self.return_drawn(machine, drawn?, false),
            Some(Sent::Thread(_)) => unreachable!("the mirrors are back"),
        }
    }

    fn take_capture(machine: &mut Machine) -> Result<RdpCapture, RenderError> {
        let capture = machine
            .take_rdp_commands()
            .expect("a cartridge machine has the RDP command interface");
        if capture.incomplete {
            return Err(RenderError::IncompleteCapture);
        }
        Ok(capture)
    }

    /// Submit `capture` and return what it can write.
    fn enqueue_capture(&mut self, capture: &RdpCapture) -> Result<Vec<Range<usize>>, RenderError> {
        let (mirrors, mut processor) = self.exchange()?;
        mirrors.enqueue_capture(&mut processor, capture)
    }

    fn publish(
        &mut self,
        machine: &mut Machine,
        targets: Vec<Range<usize>>,
        filtered: bool,
    ) -> Result<(), RenderError> {
        let (mirrors, mut processor) = self.exchange()?;
        let drawn = mirrors.read_back(&mut processor, targets)?;
        self.return_drawn(machine, drawn, filtered)
    }

    fn return_drawn(
        &mut self,
        machine: &mut Machine,
        drawn: Drawn,
        filtered: bool,
    ) -> Result<(), RenderError> {
        self.mirrors().return_drawn(machine, drawn, filtered)?;
        self.publications_in_context += 1;
        Ok(())
    }

    /// Recycle native resources between publications without scanning out.
    pub(crate) fn rotate_frame_context(&mut self) -> Result<(), RenderError> {
        self.rdp
            .rotate_frame_context()
            .map_err(RenderError::Renderer)?;
        self.publications_in_context = 0;
        Ok(())
    }

    /// Scan out the field that just started. Without `picture`, submit the
    /// scanout so that later ones continue exactly, but wait for none of it
    /// and leave no frame or image.
    ///
    /// If [`Self::sends_fields`], output that the machine still defers is
    /// drawn first. Otherwise, or without `picture`, the caller must have
    /// published it.
    pub(crate) fn scan_out(
        &mut self,
        machine: &mut Machine,
        picture: bool,
    ) -> Result<(), RenderError> {
        // Drop any earlier candidate if synchronization or publication fails.
        let mut readback = std::mem::take(&mut self.readback);
        let registers = machine
            .video_registers()
            .expect("a cartridge machine has a VI");
        let factor = self.rdp.scale().factor();
        let sends = self.sends_fields();
        let (mirrors, mut processor) = self.exchange()?;
        let (upload, filtered) = mirrors.take_memory(machine)?;
        if picture
            && sends
            && let Some(capture) = machine.send_rdp_output()
        {
            drop(processor);
            // The mirrors lack the new drawing, so no field can repeat this
            // one or an earlier one.
            self.readback.submitted();
            debug_assert!(!filtered, "output is deferred only over plain storage");
            return self.send_field(upload, capture, registers);
        }
        // Both views are complete here. Compare before overwriting the
        // last scanout's source, even when alternating framebuffers.
        let repeat = picture
            && upload.ranges.is_some()
            && readback.matches(registers, factor, &mirrors.rdram, &mirrors.scratch);
        mirrors.upload(&mut processor, &upload)?;
        drop(processor);
        self.set_vi_registers(registers)?;
        if !picture {
            // The skipped field has no pixels for a later repeat to reuse.
            self.frame = None;
            self.pending = None;
            self.image = None;
            self.rdp.skip_scanout().map_err(RenderError::Renderer)?;
        } else if self.device.is_frontend() {
            self.image = self.rdp.scanout_image().map_err(RenderError::Renderer)?;
        } else if self.pend_pictures {
            self.frame = None;
            self.pending = None;
            self.pending = readback
                .scan_pending(&mut self.rdp, registers, repeat)
                .map_err(RenderError::Renderer)?;
            self.readback = readback;
        } else {
            self.pending = None;
            self.frame = Some(
                readback
                    .scan(&mut self.rdp, registers, repeat)
                    .map_err(RenderError::Renderer)?,
            );
            self.readback = readback;
        }
        self.publications_in_context = 0;
        Ok(())
    }

    fn set_vi_registers(&mut self, registers: [u32; 14]) -> Result<(), RenderError> {
        for (register, value) in VI_REGISTERS.into_iter().zip(registers) {
            self.rdp
                .set_vi_register(register, value)
                .map_err(RenderError::Renderer)?;
        }
        Ok(())
    }

    /// Draw `capture` and scan the field out, without waiting for either (on
    /// a frontend's device only if the renderer imports RDRAM). The
    /// drawing stays unpublished until the guest needs it or the next field
    /// starts.
    fn send_field(
        &mut self,
        upload: Upload,
        capture: RdpCapture,
        registers: [u32; 14],
    ) -> Result<(), RenderError> {
        if capture.incomplete {
            return Err(RenderError::IncompleteCapture);
        }
        self.frame = None;
        self.pending = None;
        if self.device.is_frontend() {
            // Only the thread that runs requests may use a frontend's queue.
            let (mirrors, mut processor) = self.exchange()?;
            mirrors.upload(&mut processor, &upload)?;
            let targets = mirrors.enqueue_capture(&mut processor, &capture)?;
            drop(processor);
            self.set_vi_registers(registers)?;
            self.image = self.rdp.scanout_image().map_err(RenderError::Renderer)?;
            self.sent = Some(Sent::Submitted(targets));
            self.publications_in_context = 0;
            return Ok(());
        }
        let work = self.work(upload, capture, Some(registers));
        let pending = self.rdp.send_field(work);
        self.pending = Some(pending.map_err(RenderError::Renderer)?);
        self.publications_in_context = 0;
        Ok(())
    }

    /// Draw `capture` between field starts without waiting for it. It loads
    /// the memory that the machine holds now.
    fn send_drawing(
        &mut self,
        machine: &mut Machine,
        capture: RdpCapture,
    ) -> Result<(), RenderError> {
        if capture.incomplete {
            return Err(RenderError::IncompleteCapture);
        }
        self.readback.submitted();
        let (upload, filtered) = self.mirrors().take_memory(machine)?;
        debug_assert!(!filtered, "output is deferred only over plain storage");
        if self.device.is_frontend() {
            // Only the thread that runs requests may use a frontend's queue.
            let (mirrors, mut processor) = self.exchange()?;
            mirrors.upload(&mut processor, &upload)?;
            let targets = mirrors.enqueue_capture(&mut processor, &capture)?;
            drop(processor);
            self.sent = Some(Sent::Submitted(targets));
            // The GPU starts now rather than at the next wait.
            return self.rdp.flush_commands().map_err(RenderError::Renderer);
        }
        let work = self.work(upload, capture, None);
        self.rdp.send_drawing(work).map_err(RenderError::Renderer)
    }

    /// The work of the renderer's thread for `capture`, and for a scanout if
    /// there are `registers`. It takes the mirrors along.
    fn work(
        &mut self,
        upload: Upload,
        capture: RdpCapture,
        registers: Option<[u32; 14]>,
    ) -> impl FnOnce(Processor<'_>) -> Result<(), RdpError> + Send + use<> {
        #[cfg(test)]
        let refuse = self.refuse_field;
        self.mirrors();
        let mut mirrors = self.mirrors.take().expect("at home");
        let (result, receiver) = mpsc::channel();
        self.sent = Some(Sent::Thread(receiver));
        move |mut processor| {
            let mut draw = || {
                mirrors.upload(&mut processor, &upload)?;
                let targets = mirrors.enqueue_capture(&mut processor, &capture)?;
                #[cfg(test)]
                if refuse {
                    processor
                        .submit(&CommandList::refused())
                        .map_err(RenderError::Renderer)?;
                }
                if let Some(registers) = registers {
                    let registers: Vec<_> = VI_REGISTERS.into_iter().zip(registers).collect();
                    processor
                        .scan_out(&registers)
                        .map_err(RenderError::Renderer)?;
                }
                mirrors.read_back(&mut processor, targets)
            };
            let drawn = draw();
            let failure = match &drawn {
                Ok(_) => Ok(()),
                Err(RenderError::Renderer(error)) => Err(*error),
                Err(_) => Err(RdpError::Internal),
            };
            // Nobody takes them from a renderer that is gone.
            let _ = result.send((mirrors, drawn));
            failure
        }
    }
}

impl Mirrors {
    fn new(bytes: usize) -> Self {
        Self {
            rdram: vec![0; bytes],
            hidden: vec![0; bytes / 2],
            scratch: vec![0; bytes],
            hidden_scratch: vec![0; bytes / 2],
            synced: false,
            targets: WriteTargets::default(),
            draws: None,
        }
    }

    /// Copy what the machine may have changed since the renderer last matched
    /// it. This alone needs the machine, which can go on afterwards.
    ///
    /// The machine reports which pages anything other than this renderer's
    /// completions may have written ([`Machine::take_rdram_writes_for_rdp`]),
    /// and only those are copied. Outside them, `scratch` and
    /// `hidden_scratch` already equal the mirrors.
    /// Also returns whether the copy differs from raw storage. Incremental
    /// tracking is available only with stable, identity-mapped RDRAM.
    fn take_memory(&mut self, machine: &mut Machine) -> Result<(Upload, bool), RenderError> {
        let written = machine.take_rdram_writes_for_rdp();
        let check_storage = written.is_none();
        let all = std::iter::once(0..self.rdram.len() as u32);
        // Until the upload, only its page list knows what differs.
        let (synced, ranges) = match (std::mem::take(&mut self.synced), written) {
            (true, Some(ranges)) => (true, ranges),
            (synced, _) => (synced, all.collect()),
        };
        for range in &ranges {
            let bytes = range.start as usize..range.end as usize;
            let values = hidden_range(&bytes);
            if !machine.read_rdram_for_rdp(range.start, &mut self.scratch[bytes])
                || !machine.read_hidden_rdram_for_rdp(range.start, &mut self.hidden_scratch[values])
            {
                // Nothing was sent, but the scratch buffers may have changed.
                return Err(RenderError::UnmappedRdram);
            }
        }
        let filtered = check_storage
            && machine.observe_bytes(pinch64_core::PhysicalAddress(0), self.scratch.len())
                != Some(self.scratch.as_slice());
        #[cfg(debug_assertions)]
        let expected = {
            let mut expected = (vec![0; self.rdram.len()], vec![0; self.hidden.len()]);
            assert!(machine.read_rdram_for_rdp(0, &mut expected.0));
            assert!(machine.read_hidden_rdram_for_rdp(0, &mut expected.1));
            expected
        };
        let upload = Upload {
            ranges: synced.then_some(ranges),
            #[cfg(debug_assertions)]
            expected,
        };
        Ok((upload, filtered))
    }

    /// Make the renderer hold what [`Self::take_memory`] copied, sending only
    /// what changed.
    fn upload(
        &mut self,
        processor: &mut Processor<'_>,
        upload: &Upload,
    ) -> Result<(), RenderError> {
        match &upload.ranges {
            Some(ranges) => self.upload_changes(processor, ranges),
            None => self.upload_all(processor),
        }
        .map_err(RenderError::Renderer)?;
        #[cfg(debug_assertions)]
        self.check_synced(processor, &upload.expected)?;
        self.synced = true;
        Ok(())
    }

    /// For a renderer with unknown contents.
    fn upload_all(&mut self, processor: &mut Processor<'_>) -> Result<(), RdpError> {
        let mut access = processor.rdram()?;
        access
            .write(0, &self.scratch)
            .expect("renderer RDRAM has the machine's size");
        access.finish()?;
        self.rdram.copy_from_slice(&self.scratch);
        processor.write_hidden_rdram(0, &self.hidden_scratch)?;
        self.hidden.copy_from_slice(&self.hidden_scratch);
        Ok(())
    }

    fn upload_changes(
        &mut self,
        processor: &mut Processor<'_>,
        ranges: &[Range<u32>],
    ) -> Result<(), RdpError> {
        let mut runs = Vec::new();
        for range in ranges {
            let bytes = range.start as usize..range.end as usize;
            let start = bytes.start;
            runs.extend(
                upload_spans(&self.rdram[bytes.clone()], &self.scratch[bytes])
                    .map(|run| start + run.start..start + run.end),
            );
        }
        if !runs.is_empty() {
            let mut access = processor.rdram()?;
            for run in &runs {
                access
                    .write(run.start, &self.scratch[run.clone()])
                    .expect("renderer RDRAM has the machine's size");
            }
            access.finish()?;
            for run in runs {
                self.rdram[run.clone()].copy_from_slice(&self.scratch[run]);
            }
        }
        // Dirty ranges can be far apart. Write the changed span within each
        // range so the gaps between them do not reach the renderer.
        let spans: Vec<_> = ranges
            .iter()
            .filter_map(|range| {
                let values = hidden_range(&(range.start as usize..range.end as usize));
                let span = changed_span(
                    &self.hidden[values.clone()],
                    &self.hidden_scratch[values.clone()],
                )?;
                Some(values.start + span.start..values.start + span.end)
            })
            .collect();
        if !spans.is_empty() {
            processor.write_hidden_spans(
                spans
                    .iter()
                    .map(|span| (span.start, &self.hidden_scratch[span.clone()])),
            )?;
            for span in spans {
                self.hidden[span.clone()].copy_from_slice(&self.hidden_scratch[span]);
            }
        }
        Ok(())
    }

    /// Debug builds confirm that a sync leaves the renderer and its mirrors
    /// holding exactly the machine's RDRAM and hidden RDRAM, read afresh.
    #[cfg(debug_assertions)]
    fn check_synced(
        &self,
        processor: &mut Processor<'_>,
        (expected, expected_hidden): &(Vec<u8>, Vec<u8>),
    ) -> Result<(), RenderError> {
        let (rdram, hidden) = self.read_all(processor)?;
        assert!(
            rdram == *expected && hidden == *expected_hidden,
            "the renderer does not hold the machine's RDRAM after a sync"
        );
        assert!(
            self.rdram == *expected && self.hidden == *expected_hidden,
            "the mirrors do not hold the machine's RDRAM after a sync"
        );
        assert!(
            self.scratch == *expected && self.hidden_scratch == *expected_hidden,
            "the scratch buffers do not hold the machine's RDRAM after a sync"
        );
        Ok(())
    }

    /// The renderer's whole RDRAM and hidden RDRAM.
    #[cfg(debug_assertions)]
    fn read_all(&self, processor: &mut Processor<'_>) -> Result<(Vec<u8>, Vec<u8>), RenderError> {
        let mut rdram = vec![0; self.rdram.len()];
        let access = processor.rdram().map_err(RenderError::Renderer)?;
        access
            .read(0, &mut rdram)
            .expect("renderer RDRAM has the machine's size");
        access.finish().map_err(RenderError::Renderer)?;
        let mut hidden = vec![0; self.hidden.len()];
        processor
            .read_hidden_rdram(0, &mut hidden)
            .map_err(RenderError::Renderer)?;
        Ok((rdram, hidden))
    }

    /// Submit `capture` and return what it can write.
    fn enqueue_capture(
        &mut self,
        processor: &mut Processor<'_>,
        capture: &RdpCapture,
    ) -> Result<Vec<Range<usize>>, RenderError> {
        let (commands, targets) = self.prepare_capture(capture)?;
        processor.submit(&commands).map_err(RenderError::Renderer)?;
        Ok(targets)
    }

    /// The renderer's commands for `capture`, and what they can write.
    fn prepare_capture(
        &mut self,
        capture: &RdpCapture,
    ) -> Result<(CommandList, Vec<Range<usize>>), RenderError> {
        // From here until the mirrors take the readback, they may not match.
        self.synced = false;
        let flushes = self.boundary_flushes(capture);
        let mut boundaries = capture.submission_boundaries.iter().zip(flushes).peekable();
        let mut list = CommandList::default();
        for (index, command) in capture.commands.iter().enumerate() {
            let mut seal = false;
            while let Some((_, flush)) = boundaries.next_if(|&(&at, _)| at == index) {
                seal |= flush;
            }
            if seal {
                list.seal_render_pass();
            }
            self.targets.observe(command);
            if let Some(draws) = &mut self.draws {
                draws.observe((command[0] >> 24) & 0x3f, self.targets.color);
            }
            list.command(command).map_err(RenderError::Command)?;
        }
        Ok((list, self.targets.take(self.rdram.len())))
    }

    /// Whether each submission boundary of `capture` needs its own renderer
    /// pass. paraLLEl-RDP already starts a pass whenever the color or depth
    /// image changes, so a boundary only matters inside a pass whose images
    /// stay the same across it. Preserve the boundary when local framebuffer
    /// state can differ from a reload, or earlier work can affect feedback
    /// within the next submission. Also preserve it when that submission
    /// loads a texture from what an earlier one drew: a pass loads all its
    /// textures before it draws, and only writes RDRAM when it ends.
    fn boundary_flushes(&self, capture: &RdpCapture) -> Vec<bool> {
        let rdram = self.rdram.len();
        let mut state = self.targets.clone();
        state.pending.clear();
        // Bound the pass height for each image configuration across the capture.
        let mut rows: HashMap<PassImages, usize> = HashMap::new();
        // At each boundary the images, whether the next submission needs its
        // own pass for a texture, and whether a draw of it can read color.
        let mut at_boundaries = Vec::with_capacity(capture.submission_boundaries.len());
        let mut boundaries = capture.submission_boundaries.iter().peekable();
        let mut drew = false;
        // The texture image is unknown until the capture sets it.
        let mut texture = None;
        // Loads that follow a draw in the same submission, by boundary.
        let mut loads = Vec::new();
        // What draws write since the latest boundary, and what they wrote
        // between it and the previous boundary known to need its own pass.
        let mut own = Pages::new(rdram);
        let mut earlier = Pages::new(rdram);
        for (index, command) in capture.commands.iter().enumerate() {
            while boundaries.next_if(|&&boundary| boundary == index).is_some() {
                at_boundaries.push((state.images, false, false));
                drew = false;
                earlier.append(&mut own);
            }
            state.observe(command);
            for range in state.pending.drain(..) {
                own.insert(range);
            }
            let opcode = (command[0] >> 24) & 0x3f;
            if opcode == 0x3d {
                texture = Some((
                    command[1] & 0xff_ffff,
                    (command[0] & 1023) + 1,
                    command[0] >> 19 & 3,
                ));
            }
            if let (Some(images), Some(end)) = (state.images, state.pass_height(command)) {
                drew = true;
                let most = rows.entry(images).or_default();
                *most = (*most).max(end);
                if let Some((_, _, reads_color)) = at_boundaries.last_mut() {
                    *reads_color |= !state.ignores_color;
                }
            } else if matches!(opcode, 0x30 | 0x33 | 0x34)
                && let Some(boundary) = at_boundaries.len().checked_sub(1)
            {
                let span = texture.map(|texture| {
                    pinch64_core::rdp_texture_load_span(texture, [command[0], command[1]])
                });
                let reads_earlier = match span {
                    Some(Some(span)) => earlier.meets(span),
                    Some(None) => false,
                    None => !earlier.is_empty(),
                };
                if reads_earlier {
                    at_boundaries[boundary].1 = true;
                    earlier.clear();
                }
                if drew {
                    loads.push((boundary, state.images, span));
                }
            }
        }
        // tmem_upload_needs_flush tests the texture base against the current
        // pass height, and upload and primitive limits also end a pass. A
        // taller or longer preceding pass could then expose this submission's
        // own draw to its load. Start fresh at the submission, never between
        // its commands, unless the load reads nothing that any pass of the
        // same images in the capture can write.
        for (boundary, images, span) in loads {
            let reads_pass = match (images, span) {
                (_, Some(None)) => false,
                (Some(images), Some(Some(span))) => rows
                    .get(&images)
                    .is_none_or(|&end| images.may_read(span, end, rdram)),
                _ => true,
            };
            at_boundaries[boundary].1 |= reads_pass;
        }
        // A boundary at the end of the capture splits nothing.
        at_boundaries.resize(capture.submission_boundaries.len(), (None, false, false));
        at_boundaries
            .into_iter()
            .map(|(images, feedback, reads_color)| {
                feedback
                    || images.is_some_and(|images| {
                        rows.get(&images)
                            .is_some_and(|&end| !images.merges_passes(end, reads_color, rdram))
                    })
            })
            .collect()
    }

    /// Wait for the drawing and read what it can have written, `targets`.
    /// This needs the machine no more than the drawing did.
    fn read_back(
        &mut self,
        processor: &mut Processor<'_>,
        targets: Vec<Range<usize>>,
    ) -> Result<Drawn, RenderError> {
        let access = processor.rdram().map_err(RenderError::Renderer)?;
        for range in &targets {
            access
                .read(range.start, &mut self.scratch[range.clone()])
                .expect("targets lie within RDRAM");
        }
        access.finish().map_err(RenderError::Renderer)?;
        let mut hidden_changes = Vec::with_capacity(targets.len());
        for range in &targets {
            let values = hidden_range(range);
            let first = values.start;
            let readback = &mut self.hidden_scratch[values.clone()];
            processor
                .read_hidden_rdram(first, readback)
                .map_err(RenderError::Renderer)?;
            // Keep only the two ninth bits per halfword. Normally every byte
            // already fits. Repair wider values in both scratch and the
            // renderer, since the next sync skips unchanged pages.
            if readback.iter().fold(0, |bits, value| bits | value) > 0b11 {
                for value in &mut *readback {
                    *value &= 0b11;
                }
                processor
                    .write_hidden_rdram(first, readback)
                    .map_err(RenderError::Renderer)?;
            }
            hidden_changes.push(changed_span(&self.hidden[values], readback));
        }
        #[cfg(debug_assertions)]
        self.check_targets(processor, &targets)?;
        let changes = targets
            .iter()
            .map(|range| changed_span(&self.rdram[range.clone()], &self.scratch[range.clone()]))
            .collect();
        // Only loads change TMEM and each reads RDRAM, so every change ends a
        // submission here: returning it keeps the machine's record current.
        let tmem = processor
            .tmem()
            .map_err(RenderError::Renderer)?
            .into_boxed_slice()
            .try_into()
            .expect("TMEM has its fixed size");
        Ok(Drawn {
            targets,
            changes,
            hidden_changes,
            tmem,
        })
    }

    /// Publish what [`Self::read_back`] found to the machine.
    fn return_drawn(
        &mut self,
        machine: &mut Machine,
        drawn: Drawn,
        filtered: bool,
    ) -> Result<(), RenderError> {
        // The machine's own bound decides when deferred output is observed,
        // so it must contain everything read back here.
        debug_assert!(
            drawn.targets.iter().all(|range| machine
                .rdp_footprint_writes_cover(range.clone())
                .unwrap_or(true)),
            "the machine's RDP footprint misses write targets {:x?}",
            drawn.targets
        );
        let mut writes = Vec::new();
        for (range, change) in drawn.targets.iter().zip(drawn.changes) {
            let address = pinch64_core::PhysicalAddress(range.start as u32);
            append_data_writes(
                &mut writes,
                range.start,
                &self.rdram[range.clone()],
                &self.scratch[range.clone()],
                change,
                machine.observe_bytes(address, range.len()),
                filtered,
            )?;
        }
        let mut hidden_writes = Vec::new();
        for (range, change) in drawn.targets.iter().zip(drawn.hidden_changes) {
            let values = hidden_range(range);
            let address = 2 * values.start as u32;
            let after = &self.hidden_scratch[values.clone()];
            let stored = machine.observe_hidden_rdram(address, values.len());
            for run in runs_to_write(&self.hidden[values], after, change, stored) {
                hidden_writes.push(RdpHiddenWrite {
                    address: address + 2 * run.start as u32,
                    values: &after[run],
                });
            }
        }
        machine
            .finish_rdp_submission(RdpCompletion {
                writes: &writes,
                hidden: &hidden_writes,
                tmem: Some(&drawn.tmem),
            })
            .map_err(RenderError::Completion)?;
        for range in &drawn.targets {
            self.rdram[range.clone()].copy_from_slice(&self.scratch[range.clone()]);
            let values = hidden_range(range);
            self.hidden[values.clone()].copy_from_slice(&self.hidden_scratch[values]);
        }
        self.synced = true;
        if let Some(draws) = &mut self.draws {
            draws.publications += 1;
        }
        Ok(())
    }

    /// Debug builds confirm that the renderer changed nothing outside the
    /// submission's write targets, which the readback alone relies on.
    #[cfg(debug_assertions)]
    fn check_targets(
        &self,
        processor: &mut Processor<'_>,
        targets: &[Range<usize>],
    ) -> Result<(), RenderError> {
        let (mut rdram, mut hidden) = self.read_all(processor)?;
        for range in targets {
            rdram[range.clone()].copy_from_slice(&self.rdram[range.clone()]);
            let values = hidden_range(range);
            hidden[values.clone()].copy_from_slice(&self.hidden[values]);
        }
        assert!(
            rdram == self.rdram && hidden == self.hidden,
            "the renderer wrote RDRAM outside the submission's write targets {targets:x?}"
        );
        Ok(())
    }
}

/// The hidden RDRAM values (one per halfword) that cover the bytes of `range`.
fn hidden_range(range: &Range<usize>) -> Range<usize> {
    range.start / 2..range.end.div_ceil(2)
}

/// The pinned renderer's tile initialization reads both bound planes through
/// the deduced image height, including pixels outside the primitive's write
/// bounds. Upper-bound the height by the scissor and include depth and hidden
/// coverage even when the mode would use fewer inputs.
fn draw_avoids_dirty_pages(
    registers: RdpDrawRegisters,
    dirty: &Range<usize>,
    rdram: usize,
    after_load: bool,
) -> bool {
    let (Some([format, color]), Some([_, depth]), Some([_, scissor])) = (
        registers.color_image,
        registers.depth_image,
        registers.scissor,
    ) else {
        return false;
    };
    let color_bpp = match format >> 19 & 31 {
        2 => 2,
        3 => 4,
        _ => return false,
    };
    // The renderer bounds its last active quarter scanline by the upper scissor coordinate minus one.
    // Keep a one-row envelope for an empty scissor.
    let height = (scissor & 0xfff).div_ceil(4).max(1) as usize;
    let pixels = ((format & 1023) as usize + 1) * height;
    let color = (color & 0xff_ffff) as usize;
    let depth = (depth & 0xff_ffff) as usize;
    // The window requires identity-mapped RDRAM. At native scale the pinned
    // shader masks depth indices for data and hidden reads, and mirrored page
    // indices wrap too. For load-to-draw, check the full plane at that physical
    // address. The usual bounds below still reject a plane that itself wraps.
    let depth = if after_load {
        depth & (rdram - 1)
    } else {
        depth
    };
    let disjoint = |a: &Range<usize>, b: &Range<usize>| a.end <= b.start || b.end <= a.start;
    let color_plane = color..color + pixels * color_bpp;
    let depth_plane = depth..depth + pixels * 2;
    color.is_multiple_of(8)
        && depth.is_multiple_of(8)
        && color_plane.end <= rdram
        && depth_plane.end <= rdram
        && disjoint(&color_plane, &depth_plane)
        && disjoint(&color_plane, dirty)
        && disjoint(&depth_plane, dirty)
}

/// A set of RDRAM pages, for address ranges before wrapping at its size.
struct Pages {
    rdram: usize,
    bits: Vec<u64>,
    latest: Range<usize>,
}

impl Pages {
    const BYTES: usize = 4096;

    fn new(rdram: usize) -> Self {
        Self {
            rdram,
            bits: vec![0; rdram.div_ceil(Self::BYTES * 64)],
            latest: 0..0,
        }
    }

    fn pages(rdram: usize, range: Range<usize>) -> impl Iterator<Item = usize> {
        let first = range.start / Self::BYTES;
        let end = if range.is_empty() {
            first
        } else {
            range.end.div_ceil(Self::BYTES)
        };
        let count = rdram / Self::BYTES;
        (first..end.min(first + count)).map(move |page| page % count)
    }

    fn insert(&mut self, range: Range<usize>) {
        // Draws in a row often cover the same rows.
        if range != self.latest {
            for page in Self::pages(self.rdram, range.clone()) {
                self.bits[page / 64] |= 1 << (page % 64);
            }
            self.latest = range;
        }
    }

    fn append(&mut self, other: &mut Self) {
        for (bits, more) in self.bits.iter_mut().zip(&mut other.bits) {
            *bits |= std::mem::take(more);
        }
        other.latest = 0..0;
    }

    fn clear(&mut self) {
        self.bits.fill(0);
        self.latest = 0..0;
    }

    fn is_empty(&self) -> bool {
        self.bits.iter().all(|&bits| bits == 0)
    }

    /// Whether RDRAM `span`, an address and byte count, meets a page.
    fn meets(&self, (address, bytes): (u64, u64)) -> bool {
        let start = address as usize;
        let end = start.saturating_add(usize::try_from(bytes).unwrap_or(usize::MAX));
        Self::pages(self.rdram, start..end).any(|page| self.bits[page / 64] & 1 << (page % 64) != 0)
    }
}

/// The images of one paraLLEl-RDP pass, as the renderer receives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PassImages {
    /// Raw 24-bit color image address, width in pixels and the renderer's
    /// framebuffer format.
    color: u32,
    width: usize,
    format: PassFormat,
    /// Raw 24-bit depth image address.
    depth: u32,
}

/// The color image formats, as upstream maps the size and format codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PassFormat {
    Rgba16,
    Rgba32,
    I8,
    /// I4 and IA88, which always keep their boundaries.
    Other,
}

impl PassImages {
    /// Whether draws reaching `rows` lines in these images give the same
    /// RDRAM in one renderer pass as in passes separated at a submission.
    /// `reads_color` is whether a draw of the submission after the boundary
    /// can read the color image.
    fn merges_passes(self, rows: usize, reads_color: bool, rdram: usize) -> bool {
        // RGBA16 and 32-bit color decode the same memory color from
        // pass-local state as from a reload. Odd I8 pixels decode retained
        // red within a pass and the stored green after a reload. That only
        // matters to a submission that reads them: what a pass stores for a
        // pixel is its last write either way.
        let bytes_per_pixel = match self.format {
            PassFormat::Rgba16 => 2,
            PassFormat::Rgba32 => 4,
            PassFormat::I8 if !reads_color => 1,
            PassFormat::I8 | PassFormat::Other => return false,
        };
        // The pass keeps local color and depth, so their memory must not
        // meet, including through the RDRAM wrap. Equal raw bases select the
        // renderer's alias specialization, whose depth derived from color
        // differs from a reload too (its DZ takes coverage from other bits).
        let color = (self.color as usize & !(bytes_per_pixel - 1)) % rdram;
        let depth = (self.depth as usize & !1) % rdram;
        let color_len = self.width * rows * bytes_per_pixel;
        let depth_len = self.width * rows * 2;
        let meets = |start: usize, len: usize, other: usize| {
            // Whether `other` lies in the wrapped range from `start`.
            len >= rdram || (other + rdram - start) % rdram < len
        };
        color_len + depth_len < rdram
            && !meets(color, color_len, depth)
            && !meets(depth, depth_len, color)
    }

    /// Whether RDRAM `span`, an address and byte count before wrapping,
    /// meets either image over a pass `rows` lines tall.
    fn may_read(self, (address, bytes): (u64, u64), rows: usize, rdram: usize) -> bool {
        let bytes_per_pixel = match self.format {
            PassFormat::Rgba16 => 2,
            PassFormat::Rgba32 => 4,
            PassFormat::I8 => 1,
            PassFormat::Other => return true,
        };
        let color = (self.color as usize & !(bytes_per_pixel - 1)) % rdram;
        let depth = (self.depth as usize & !1) % rdram;
        let start = (address % rdram as u64) as usize;
        let len = usize::try_from(bytes).unwrap_or(usize::MAX);
        let meets = |base: usize, image: usize| {
            len >= rdram
                || image >= rdram
                || (base + rdram - start) % rdram < len
                || (start + rdram - base) % rdram < image
        };
        meets(color, self.width * rows * bytes_per_pixel) || meets(depth, self.width * rows * 2)
    }
}

/// The RDRAM that RDP commands can write, tracked from the command stream.
///
/// paraLLEl-RDP writes RDRAM only when it ends a render pass. It addresses
/// the bound color image and the depth image from their start addresses
/// (rounded down to a whole pixel: `push.addr_index = fb.addr >> 1` and so on),
/// `width` pixels per line for a deduced number of lines clipped by the
/// primitive and the scissor. Triangle spans also start at the higher of the
/// primitive's top edge and the scissor's top edge (`Renderer::allocate_span_jobs`
/// and `update_deduced_height` in `rdp_renderer.cpp`). Addresses wrap at the
/// RDRAM size. Hidden RDRAM is written for the same halfwords. Only drawing
/// commands start a render pass. A draw with Z comparison and update
/// both off cannot dirty depth, even though the pass initializes it.
#[derive(Clone, Default)]
struct WriteTargets {
    /// Color image address, width in pixels and bytes per pixel.
    color: Option<(usize, usize, usize)>,
    /// Depth image address. Upstream starts it at 0.
    depth: usize,
    /// Set Other Modes has disabled both Z comparison and update.
    depth_disabled: bool,
    /// Set Other Modes selects memory color for no input of the blender in
    /// either cycle.
    ignores_color: bool,
    /// The scissor's lower bound, in quarter lines. Upstream starts it at 0.
    scissor_ylo: usize,
    scissor_yhi: usize,
    /// The raw depth image address and the current images, once a color
    /// image is set.
    raw_depth: u32,
    images: Option<PassImages>,
    pending: Vec<Range<usize>>,
}

impl WriteTargets {
    fn observe(&mut self, words: &[u32]) {
        let opcode = (words[0] >> 24) & 0x3f;
        match opcode {
            // Set Color Image: size 0 (4-bit) and 1 store a byte per pixel in
            // upstream; 2 is 16-bit and 3 is 32-bit.
            0x3f => {
                let bytes_per_pixel = [1, 1, 2, 4][(words[0] >> 19 & 3) as usize];
                let width = (words[0] & 1023) as usize + 1;
                // Upstream indexes 16- and 32-bit images by pixel, so an
                // unaligned address starts at the pixel containing it.
                let address = (words[1] & 0xff_ffff) as usize & !(bytes_per_pixel - 1);
                self.color = Some((address, width, bytes_per_pixel));
                self.images = Some(PassImages {
                    color: words[1] & 0xff_ffff,
                    width,
                    // Upstream maps size 3 to RGBA8888 whatever the format
                    // and any nonzero 16-bit format to IA88.
                    format: match (words[0] >> 19 & 3, words[0] >> 21 & 7) {
                        (2, 0) => PassFormat::Rgba16,
                        (3, _) => PassFormat::Rgba32,
                        (1, _) => PassFormat::I8,
                        _ => PassFormat::Other,
                    },
                    depth: self.raw_depth,
                });
            }
            0x3e => {
                self.depth = (words[1] & 0xff_fffe) as usize;
                self.raw_depth = words[1] & 0xff_ffff;
                if let Some(images) = &mut self.images {
                    images.depth = self.raw_depth;
                }
            }
            0x2d => {
                self.scissor_ylo = (words[0] & 0xfff) as usize;
                self.scissor_yhi = (words[1] & 0xfff) as usize;
            }
            // Match the machine's footprint. Keep the image binding for
            // pass alias checks and for a later draw that re-enables Z.
            0x2f => {
                self.depth_disabled = words[1] & 0x30 == 0;
                // P and M of both cycles, where 1 is memory color.
                self.ignores_color = [30, 28, 22, 20]
                    .iter()
                    .all(|shift| words[1] >> shift & 3 != 1);
            }
            _ => {
                if let (Some((address, width, bytes_per_pixel)), Some((first_row, end_row))) =
                    (self.color, self.write_rows(words))
                {
                    let first = width * first_row;
                    let end = width * end_row;
                    self.pending
                        .push(address + first * bytes_per_pixel..address + end * bytes_per_pixel);
                    if !self.depth_disabled {
                        self.pending
                            .push(self.depth + first * 2..self.depth + end * 2);
                    }
                }
            }
        }
    }

    fn write_rows(&self, words: &[u32]) -> Option<(usize, usize)> {
        let end = self.pass_height(words)?;
        if matches!((words[0] >> 24) & 0x3f, 0x08..=0x0f) {
            // The renderer clips triangle spans at the signed YH and the scissor.
            let yh = ((words[1] << 18) as i32) >> 18;
            let first = (yh.max(0) as usize).max(self.scissor_ylo) / 4;
            return (first < end).then_some((first, end));
        }

        // Rectangle YH and YL are unsigned. COPY and FILL set the low two
        // bits of YL. Keep the whole edge row in the readback allowance.
        let top = ((words[1] & 0xfff) as usize).max(self.scissor_ylo) / 4;
        let bottom = ((words[0] & 0xfff) as usize).min(self.scissor_yhi) / 4;
        if top <= bottom {
            Some((top, bottom + 1))
        } else {
            // Keep the original bound for inverted or fully clipped spans.
            Some((0, (self.scissor_yhi >> 2) + 1))
        }
    }

    /// Tile initialization can read outside the write span, but init_tile
    /// and finish_tile both enforce the pass height. In rdp_renderer.cpp,
    /// update_deduced_height uses the last quarter line *before* YL and
    /// scissor.yhi, even when allocate_span_jobs finds no active spans.
    fn pass_height(&self, words: &[u32]) -> Option<usize> {
        match (words[0] >> 24) & 0x3f {
            0x08..=0x0f => {
                // Triangle YL is a signed 14-bit quarter-line bound.
                let yl = ((words[0] << 18) as i32) >> 18;
                Some((yl.max(0) as usize).min(self.scissor_yhi).div_ceil(4))
            }
            // Bound every rectangle mode by the full scissor, retaining
            // the conservative first row for an empty scissor.
            0x24 | 0x25 | 0x36 => Some(self.scissor_yhi.div_ceil(4).max(1)),
            _ => None,
        }
    }

    /// The submission's targets, wrapped to `rdram` bytes, sorted and merged.
    fn take(&mut self, rdram: usize) -> Vec<Range<usize>> {
        let mut ranges = Vec::new();
        for range in self.pending.drain(..) {
            if range.len() >= rdram {
                return std::iter::once(0..rdram).collect();
            }
            let start = range.start % rdram;
            let end = start + range.len();
            if end > rdram {
                ranges.push(start..rdram);
                ranges.push(0..end - rdram);
            } else {
                ranges.push(start..end);
            }
        }
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            match merged.last_mut() {
                // Disjoint byte ranges never share a hidden value: a value
                // covers a halfword, and the gap is at least one byte.
                Some(last) if range.start <= last.end => {
                    last.end = last.end.max(range.end);
                }
                _ => merged.push(range),
            }
        }
        merged
    }
}

/// Returns what changed between `before` and `after`, which begins and ends at
/// `change`. A target bounds the draw but can include untouched bytes. The machine
/// applies data writes as plain copies with hidden values supplied separately.
fn append_data_writes<'a>(
    writes: &mut Vec<RdpWrite<'a>>,
    start: usize,
    before: &[u8],
    after: &'a [u8],
    change: Option<Range<usize>>,
    raw: Option<&[u8]>,
    filtered: bool,
) -> Result<(), RenderError> {
    let write = |run: Range<usize>| RdpWrite {
        address: (start + run.start) as u32,
        bytes: &after[run],
    };
    if filtered {
        // Low current prevents deferral. Storage is still as it was at
        // sync. An unchanged filtered byte could be untouched or a store
        // of that same value. Neither skipping it nor copying it is safe.
        let stored = raw.ok_or(RenderError::UnmappedRdram)?;
        if stored
            .iter()
            .zip(before)
            .zip(after)
            .any(|((stored, input), output)| stored != input && input == output)
        {
            return Err(RenderError::AmbiguousRdramWrite);
        }
    }
    let stored = raw.filter(|_| !filtered);
    writes.extend(runs_to_write(before, after, change, stored).map(write));
    Ok(())
}

/// The ranges of `after` that bring its changes since `before` to the machine,
/// which now holds `stored`, if that can be told. `change` is their
/// [`changed_span`].
fn runs_to_write<'a>(
    before: &'a [u8],
    after: &'a [u8],
    change: Option<Range<usize>>,
    stored: Option<&'a [u8]>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    change.into_iter().flat_map(move |span| {
        let (before, after) = (&before[span.clone()], &after[span.clone()]);
        let start = span.start;
        // Copy across gaps only if they still hold their synchronized values.
        // The machine can then map and copy the span once. An intervening
        // write can make a gap newer than the mirror.
        let whole = stored
            .is_some_and(|stored| stored[span] == *before)
            .then_some(0..after.len());
        let runs = whole
            .is_none()
            .then(|| changed_runs(before, after))
            .into_iter()
            .flatten();
        whole
            .into_iter()
            .chain(runs)
            .map(move |run| start + run.start..start + run.end)
    })
}

const COMPARE_BYTES: usize = 64;

/// The smallest range holding every difference between `before` and `after`.
fn changed_span(before: &[u8], after: &[u8]) -> Option<Range<usize>> {
    let start = first_difference(before, after)?;
    // The first difference also bounds the reverse scan. Skip full
    // blocks of unchanged padding before finding the last changed byte.
    let mut end = after.len();
    while end - start > COMPARE_BYTES
        && before[end - COMPARE_BYTES..end] == after[end - COMPARE_BYTES..end]
    {
        end -= COMPARE_BYTES;
    }
    while before[end - 1] == after[end - 1] {
        end -= 1;
    }
    Some(start..end)
}

/// The index of the first difference, comparing whole blocks first.
fn first_difference(before: &[u8], after: &[u8]) -> Option<usize> {
    let mut index = 0;
    for (a, b) in before
        .chunks(COMPARE_BYTES)
        .zip(after.chunks(COMPARE_BYTES))
    {
        if a != b {
            return Some(
                index
                    + a.iter()
                        .zip(b)
                        .position(|(a, b)| a != b)
                        .expect("blocks differ"),
            );
        }
        index += a.len();
    }
    None
}

/// Upload at most one span per dirty page, even after a full comparison.
/// Until the next draw the scratch bytes are authoritative, including
/// unchanged gaps. Publication back to the machine cannot assume this.
fn upload_spans<'a>(before: &'a [u8], after: &'a [u8]) -> impl Iterator<Item = Range<usize>> + 'a {
    const PAGE: usize = 4096;
    before
        .chunks(PAGE)
        .zip(after.chunks(PAGE))
        .enumerate()
        .filter_map(|(page, (old, new))| {
            let span = changed_span(old, new)?;
            let base = page * PAGE;
            Some(base + span.start..base + span.end)
        })
}

/// The index ranges where `after` differs from `before`, in order.
fn changed_runs<'a>(before: &'a [u8], after: &'a [u8]) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut index = 0;
    std::iter::from_fn(move || {
        let start = index + first_difference(&before[index..], &after[index..])?;
        index = start;
        while index < after.len() && before[index] != after[index] {
            index += 1;
        }
        Some(start..index)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RDRAM: usize = RDRAM_BASE_BYTES;

    fn targets(commands: &[&[u32]]) -> Vec<Range<usize>> {
        let mut targets = WriteTargets::default();
        for command in commands {
            targets.observe(command);
        }
        targets.take(RDRAM)
    }

    // Command words follow N64brew "Reality Display Processor/Commands" rev. 5947.
    const COLOR_16: [u32; 2] = [0x3f10_013f, 0x0010_0000]; // RGBA16, width 320
    const SCISSOR_240: [u32; 2] = [0x2d00_0000, 0x0050_03c0]; // lower bound 240.0
    const DEPTH: [u32; 2] = [0x3e00_0000, 0x0020_0000];
    const FILL: [u32; 2] = [0x36ff_ffff, 0]; // extends through the scissor
    const SYNC_FULL: [u32; 2] = [0x2900_0000, 0];

    #[test]
    fn only_drawing_commands_have_targets() {
        assert_eq!(targets(&[&COLOR_16, &SCISSOR_240, &DEPTH, &SYNC_FULL]), []);
    }

    #[test]
    fn a_draw_targets_the_color_and_depth_images_down_to_the_scissor() {
        // Keep a readback allowance for the row at the integral edge.
        let pixels = 320 * 241;
        assert_eq!(
            targets(&[&COLOR_16, &SCISSOR_240, &DEPTH, &FILL]),
            [
                0x10_0000..0x10_0000 + 2 * pixels,
                0x20_0000..0x20_0000 + 2 * pixels
            ]
        );
        // Upstream's depth image starts at address 0.
        assert_eq!(
            targets(&[&COLOR_16, &SCISSOR_240, &FILL]),
            [0..2 * pixels, 0x10_0000..0x10_0000 + 2 * pixels]
        );
    }

    #[test]
    fn rectangle_write_rows_keep_partial_edges_across_rdram_wrap() {
        let color = [0x3f10_0003, (RDRAM - 16) as u32]; // 8 bytes per row
        let depth = [0x3e00_0000, (RDRAM - 64) as u32];
        for opcode in [0xe4, 0xe5, 0xf6] {
            // YH=1.25, YL=2.0. COPY/FILL can store the second edge row.
            let rect = [(opcode << 24) | 8, 5, 0, 0];
            assert_eq!(
                targets(&[&color, &depth, &SCISSOR_240, &rect]),
                [0..8, RDRAM - 56..RDRAM - 40, RDRAM - 8..RDRAM]
            );
        }
    }

    #[test]
    fn clipped_rectangle_keeps_the_pass_overlap_bound() {
        let mut tracker = WriteTargets::default();
        tracker.observe(&[0x2d00_0009, 17]); // scissor from 2.25 to 4.25
        assert_eq!(tracker.write_rows(&FILL), Some((2, 5)));
        assert_eq!(tracker.pass_height(&FILL), Some(5));
        assert_eq!(tracker.write_rows(&[0x3600_0000, 20]), Some((0, 5)));
    }

    #[test]
    fn triangle_targets_stop_at_the_clipped_signed_lower_edge() {
        let scissor = [0x2d00_0000, 17]; // through the first quarter of row 4
        let triangle = [0x0800_006b, 0]; // lower edge at 26.75
        let bytes = 5 * 320 * 2;
        assert_eq!(
            targets(&[&COLOR_16, &scissor, &DEPTH, &triangle]),
            [0x10_0000..0x10_0000 + bytes, 0x20_0000..0x20_0000 + bytes]
        );
        let above_screen = [0x0800_3ffc, 0]; // signed lower edge at -1.0
        assert!(targets(&[&COLOR_16, &SCISSOR_240, &DEPTH, &above_screen]).is_empty());
    }

    #[test]
    fn triangle_targets_wrap_after_offsetting_the_first_partial_row() {
        let color = [0x3f10_0003, (RDRAM - 8) as u32]; // width 4
        let scissor = [0x2d00_0005, 0x0000_000a]; // Y from 1.25 to 2.5
        let triangle = [0x0800_0014, 0x0000_3fff]; // YH = -0.25, YL = 5
        assert_eq!(
            targets(&[&color, &scissor, &DEPTH, &triangle]),
            [0..16, 0x20_0008..0x20_0018]
        );
    }

    #[test]
    fn triangle_targets_begin_with_the_row_containing_the_triangle_top() {
        let triangle = [0x0800_0011, 9]; // Y from 2.25 to 4.25
        let row = 320 * 2;
        assert_eq!(
            targets(&[&COLOR_16, &SCISSOR_240, &DEPTH, &triangle]),
            [
                0x10_0000 + 2 * row..0x10_0000 + 5 * row,
                0x20_0000 + 2 * row..0x20_0000 + 5 * row,
            ]
        );
    }

    #[test]
    fn color_sizes_set_the_bytes_per_pixel() {
        for (size, bytes) in [(0, 1), (1, 1), (2, 2), (3, 4)] {
            let color = [0x3f00_0000 | size << 19 | 99, 0x0030_0000];
            let all = targets(&[&color, &[0x2d00_0000, 4], &DEPTH, &FILL]);
            // Two lines of 100 pixels.
            assert_eq!(all[1], 0x30_0000..0x30_0000 + 200 * bytes, "size {size}");
        }
    }

    #[test]
    fn unaligned_images_start_at_the_pixel_containing_their_address() {
        let one_line = [0x2d00_0000, 0];
        let color_16 = [0x3f10_0003, 0x0010_0001]; // RGBA16, width 4
        let depth = [0x3e00_0000, 0x0020_0003];
        assert_eq!(
            targets(&[&one_line, &color_16, &depth, &FILL]),
            [0x10_0000..0x10_0008, 0x20_0002..0x20_000a]
        );
        for (address, start) in [(0x0030_0002, 0x30_0000), (0x0030_0007, 0x30_0004)] {
            let color_32 = [0x3f18_0003, address]; // RGBA32, width 4
            assert_eq!(
                targets(&[&one_line, &color_32, &FILL])[1],
                start..start + 16,
                "32-bit image at {address:#x}"
            );
        }
        // Byte-per-pixel images start at their exact address.
        let i8_color = [0x3f08_0003, 0x0030_0003];
        let all = targets(&[&one_line, &i8_color, &FILL]);
        assert_eq!(all[1], 0x30_0003..0x30_0007);
    }

    #[test]
    fn every_drawing_opcode_has_targets() {
        let setup: [&[u32]; 3] = [&COLOR_16, &SCISSOR_240, &DEPTH];
        // Display lists usually set the two bits above the opcode (0xc8..,
        // 0xe4, 0xf6), which the RDP ignores.
        for opcode in (0x08..=0x0f)
            .chain([0x24, 0x25, 0x36])
            .flat_map(|opcode| [opcode, opcode | 0xc0])
        {
            let draw = [(opcode << 24) | 4, 0];
            let mut commands = setup.to_vec();
            commands.push(&draw);
            assert_eq!(targets(&commands).len(), 2, "opcode {opcode:#x}");
        }
        // Every other command byte, with or without the ignored top bits.
        for opcode in
            (0..0x100).filter(|opcode| !matches!(opcode & 0x3f, 0x08..=0x0f | 0x24 | 0x25 | 0x36))
        {
            let other = [opcode << 24, 0, 0, 0];
            let mut commands = setup.to_vec();
            commands.push(&other);
            assert_eq!(targets(&commands), [], "opcode {opcode:#x}");
        }
    }

    #[test]
    fn disabled_depth_keeps_color_and_earlier_depth_writes() {
        let mut tracker = WriteTargets::default();
        let off = [0xef00_00f0, 0x000f_0044];
        for command in [&COLOR_16, &SCISSOR_240, &DEPTH, &off] {
            tracker.observe(command);
        }
        assert!(tracker.take(RDRAM).is_empty());
        tracker.observe(&[0x2400_0000, 0, 0, 0]);
        let first_color_row = 0x10_0000..0x10_0280;
        assert_eq!(tracker.take(RDRAM), [first_color_row]);

        tracker.observe(&[0x2f00_00f0, 0x20]); // Z update
        tracker.observe(&[0x3600_0000, 0]);
        tracker.observe(&off);
        tracker.observe(&FILL);
        assert_eq!(
            tracker.take(RDRAM),
            [0x10_0000..0x10_0000 + 320 * 241 * 2, 0x20_0000..0x20_0280]
        );
    }

    #[test]
    fn state_persists_across_submissions() {
        let mut tracker = WriteTargets::default();
        for command in [&COLOR_16[..], &SCISSOR_240, &DEPTH] {
            tracker.observe(command);
        }
        assert_eq!(tracker.take(RDRAM), []);
        // A texture rectangle and a triangle in the next submission.
        tracker.observe(&[0x2400_0000, 0, 0, 0]);
        tracker.observe(&[0x0800_0000; 8]);
        assert_eq!(tracker.take(RDRAM).len(), 2);
        assert_eq!(tracker.take(RDRAM), []);
    }

    #[test]
    fn targets_wrap_at_the_rdram_size_and_merge() {
        // The address field holds 24 bits; upstream masks with the RDRAM size.
        let color = [0x3f10_013f, 0x007f_fff0];
        let pixels = 320 * 241;
        let depth_at_color = [0x3e00_0000, 0x003f_fff0];
        assert_eq!(
            targets(&[&color, &SCISSOR_240, &depth_at_color, &FILL]),
            [0..2 * pixels - 0x10, 0x3f_fff0..RDRAM]
        );
        // Adjacent and overlapping ranges merge; others stay apart.
        let one_line = [0x2d00_0000, 0];
        let i8_at = |address: u32| [0x3f08_0000, address];
        assert_eq!(
            targets(&[
                &one_line,
                &i8_at(0x10_0001),
                &FILL,
                &i8_at(0x10_0002),
                &FILL,
                &i8_at(0x10_0004),
                &FILL,
            ]),
            [0..2, 0x10_0001..0x10_0003, 0x10_0004..0x10_0005]
        );
    }

    #[test]
    fn a_target_as_large_as_rdram_is_all_of_it() {
        let wide = [0x3f18_03ff, 0x0010_0000]; // 32-bit, width 1024
        let scissor = [0x2d00_0000, 0x0000_0fff];
        let all = targets(&[&wide, &scissor, &FILL]);
        assert_eq!(all.as_slice(), std::slice::from_ref(&(0..RDRAM)));
    }

    #[test]
    fn uploads_bound_sparse_changes_to_each_page() {
        let before = [0xa5; 4 * 4096];
        let mut after = before;
        assert_eq!(upload_spans(&before, &after).next(), None);
        for index in [63, 64, 4095, 4096, 4101, 16383] {
            after[index] = 0x5a;
        }

        // The middle of a page can be copied, but no span crosses into the
        // next page. The third page needs no upload at all.
        let spans: Vec<_> = upload_spans(&before, &after).collect();
        assert_eq!(spans, [63..4096, 4096..4102, 16383..16384]);
    }

    #[test]
    fn sparse_upload_preserves_gaps_across_a_page_boundary() {
        use pinch64_core::{CartridgeImage, PhysicalAddress, VirtualAddress};

        let mut rom = vec![0; 0x1004];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let mut machine = Machine::load_cartridge_test_program(
            CartridgeImage::from_bytes(rom).unwrap(),
            VirtualAddress(0xffff_ffff_b000_1000),
        )
        .unwrap();
        let mut renderer = Renderer::new().unwrap();
        const BASE: usize = 0x0008_1000 - 8;
        for offset in 0..16 {
            machine
                .record_test_write(PhysicalAddress((BASE + offset) as u32), offset as u8)
                .unwrap();
        }
        renderer.sync(&mut machine).unwrap();

        for (offset, value) in [(1, 31), (7, 37), (8, 38), (13, 43)] {
            machine
                .record_test_write(PhysicalAddress((BASE + offset) as u32), value)
                .unwrap();
        }
        renderer.sync(&mut machine).unwrap();

        let expected = [0, 31, 2, 3, 4, 5, 6, 37, 38, 9, 10, 11, 12, 43, 14, 15];
        let mut actual = [0; 16];
        let access = renderer.rdp.rdram().unwrap();
        access.read(BASE, &mut actual).unwrap();
        access.finish().unwrap();
        assert_eq!(actual, expected);
        assert_eq!(renderer.mirrors().rdram[BASE..BASE + 16], expected);
    }

    #[test]
    fn two_dirty_pages_publish_their_hidden_values() {
        use pinch64_core::{CartridgeImage, ExecutionExit, RunRequest, VirtualAddress};

        const ENTRY: u64 = 0xffff_ffff_8000_0400;
        const FIRST: usize = 0x0008_0000 / 2;
        const SECOND: usize = 0x0020_0000 / 2;
        const GAP: usize = 0x0012_0000 / 2;
        let words: [u32; 8] = [
            0x3c08_a008, // t0 = uncached first page
            0x3c09_a020, // t1 = uncached second page
            0xa500_0000, // sh zero, 0(t0): initialize both hidden values to zero
            0xa520_0000, // sh zero, 0(t1)
            0x240a_0001, // t2 = 1
            0xa50a_0000, // sh t2, 0(t0): set both ninth bits of the halfword
            0xa52a_0000, // sh t2, 0(t1)
            0,           // stop before this word
        ];
        let mut rom =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        rom[0x10..0x14].copy_from_slice(&(4 * words.len() as u32).to_be_bytes());
        rom.extend(words.into_iter().flat_map(u32::to_be_bytes));
        let mut machine =
            Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom).unwrap()).unwrap();
        let stop = |machine: &mut Machine, address| {
            let result = machine.run(RunRequest {
                stop_at: Some(VirtualAddress(address)),
                event_at: None,
                instruction_budget: 2_000_000,
            });
            assert_eq!(result.exit, ExecutionExit::ReachedPc);
        };
        let mut renderer = Renderer::new().unwrap();
        eprintln!("paraLLEl-RDP device: {}", renderer.rdp.device());
        stop(&mut machine, ENTRY + 16);
        renderer.sync(&mut machine).unwrap();
        let mut gap = [0];
        renderer.rdp.read_hidden_rdram(GAP, &mut gap).unwrap();
        for address in [FIRST, SECOND] {
            let mut value = [0xff];
            renderer.rdp.read_hidden_rdram(address, &mut value).unwrap();
            assert_eq!(value, [0]);
        }

        stop(&mut machine, ENTRY + 28);
        renderer.sync(&mut machine).unwrap();
        for (address, expected) in [(FIRST, 0b11), (GAP, gap[0]), (SECOND, 0b11)] {
            let mut value = [0xff];
            renderer.rdp.read_hidden_rdram(address, &mut value).unwrap();
            assert_eq!(value, [expected]);
        }
    }

    const ROW: usize = 0x0010_0000;

    /// A machine that waits for four pixels to be filled at [`ROW`], a renderer
    /// that holds its memory, and what the sync said about the storage. The
    /// hidden values from there on are 3, 3, 3, 3 and 1.
    fn synced_for_a_filled_row() -> (Machine, Renderer, bool) {
        use pinch64_core::{
            CartridgeImage, ExecutionExit, PhysicalAddress, RdpOutput, RunRequest, VirtualAddress,
        };

        const BASE: usize = ROW;
        const LIST: u32 = 0x500;
        let commands: [[u32; 2]; 5] = [
            [0x3f10_0003, BASE as u32], // RGBA16, four pixels wide
            [0x2d00_0000, 0x0001_0004], // 4×1 scissor
            [0x2f30_0000, 0],           // Fill cycle
            [0x3700_0000, 0],
            [0x3600_c000, 0], // Fill the four pixels in row zero
        ];
        let end = LIST + 8 * commands.len() as u32;
        let words: [u32; 7] = [
            0x3c08_a010, // t0 = uncached BASE
            0xa100_0008, // sb zero, 8(t0): clear the neighbor's even ninth bit
            0x3c08_a410, // t0 = DPC
            0x3409_0000 | LIST,
            0xad09_0000, // sw t1, DPC_START
            0x3409_0000 | end,
            0xad09_0004, // sw t1, DPC_END
        ];
        let mut rom = vec![0; 0x1000];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        rom.extend(words.into_iter().flat_map(u32::to_be_bytes));
        let mut machine = Machine::load_cartridge_test_program(
            CartridgeImage::from_bytes(rom).unwrap(),
            VirtualAddress(0xffff_ffff_b000_1000),
        )
        .unwrap();
        assert!(machine.set_rdp_output(RdpOutput::Host));
        for (offset, byte) in commands
            .into_iter()
            .flatten()
            .flat_map(u32::to_be_bytes)
            .enumerate()
        {
            machine
                .record_test_write(PhysicalAddress(LIST + offset as u32), byte)
                .unwrap();
        }
        let report = machine.run(RunRequest {
            stop_at: None,
            event_at: None,
            instruction_budget: words.len() as u64,
        });
        assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
        assert!(!machine.take_rdp_commands().unwrap().incomplete);

        let mut renderer = Renderer::new().unwrap();
        let filtered = renderer.sync(&mut machine).unwrap();
        let mut values = [0xff; 5];
        assert!(machine.read_hidden_rdram_for_rdp(BASE as u32, &mut values));
        assert_eq!(values, [3, 3, 3, 3, 1]);
        (machine, renderer, filtered)
    }

    #[test]
    fn a_newer_hidden_value_between_drawn_ones_survives_publication() {
        // The draw changes the outer two of four values. What lies between
        // comes back as the renderer got it, but the machine's has changed.
        for (renderers, published) in [([3, 3], [3, 3]), ([3, 0], [3, 3])] {
            let (mut machine, mut renderer, filtered) = synced_for_a_filled_row();
            renderer.mirrors().hidden[ROW / 2 + 1..][..2].copy_from_slice(&renderers);
            let drawn = [2, renderers[0], renderers[1], 1];
            renderer.rdp.write_hidden_rdram(ROW / 2, &drawn).unwrap();
            let target = ROW..ROW + 8;
            renderer
                .publish(&mut machine, vec![target], filtered)
                .unwrap();
            let mut values = [0xff; 5];
            assert!(machine.read_hidden_rdram_for_rdp(ROW as u32, &mut values));
            assert_eq!(values, [2, published[0], published[1], 1, 1]);
        }
    }

    #[test]
    fn publish_normalizes_wide_hidden_readback() {
        const BASE: usize = ROW;
        let (mut machine, mut renderer, filtered) = synced_for_a_filled_row();
        let mut values = [0xff; 5];

        // Inject the draw's hidden readback. The wider values exercise both a
        // changed pair of ninth bits and a pair that already matches the machine.
        renderer
            .rdp
            .write_hidden_rdram(BASE / 2, &[0xfe, 0, 0x83, 3])
            .unwrap();
        renderer
            .rdp
            .read_hidden_rdram(BASE / 2, &mut values)
            .unwrap();
        assert_eq!(values, [0xfe, 0, 0x83, 3, 1]);

        let target = BASE..BASE + 8;
        renderer
            .publish(&mut machine, vec![target], filtered)
            .unwrap();
        assert!(!machine.rdp_output_pending());
        assert!(machine.read_hidden_rdram_for_rdp(BASE as u32, &mut values));
        assert_eq!(values, [2, 0, 3, 3, 1]);
        renderer
            .rdp
            .read_hidden_rdram(BASE / 2, &mut values)
            .unwrap();
        assert_eq!(values, [2, 0, 3, 3, 1]);
    }

    #[test]
    fn recycling_between_publications_keeps_draw_state_without_scanning_out() {
        use pinch64_core::{CartridgeImage, ExecutionExit, PhysicalAddress, RdpOutput, RunRequest};

        // Two lists in one field. Only the first sets the target and fill mode.
        let mut words = vec![0x3c08_a410u32]; // DPC
        for (start, end) in [(0x500, 0x528), (0x528, 0x538)] {
            words.extend([
                0x3409_0000 | start,
                0xad09_0000,
                0x3409_0000 | end,
                0xad09_0004,
            ]);
        }
        words.resize((0x500 - 0x400) / 4, 0);
        words.extend(
            [
                RGBA16,
                SCISSOR,
                [0x2f30_0000, 0],
                [0x3700_0000, 0xf801_f801], // red
                WHOLE,
                [0x3700_0000, 0x07c1_07c1], // green
                INTERIOR,
            ]
            .into_iter()
            .flatten(),
        );
        let mut rom =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        rom[0x10..0x14].copy_from_slice(&(4 * words.len() as u32).to_be_bytes());
        rom.extend(words.into_iter().flat_map(u32::to_be_bytes));
        for over in [0, 1] {
            let mut machine =
                Machine::start_cartridge_ipl3(CartridgeImage::from_bytes(rom.clone()).unwrap())
                    .unwrap();
            assert!(machine.set_rdp_output(RdpOutput::Host));

            let mut renderer = Renderer::new().unwrap();
            // Reach the real recycle boundary without a long GPU stress run in CI.
            renderer.publications_in_context = PUBLICATIONS_PER_CONTEXT - 1;
            for (expected, count) in [(0xf801_f801, PUBLICATIONS_PER_CONTEXT), (0x07c1_07c1, 1)] {
                if expected == 0x07c1_07c1 {
                    // A call that publishes twice can step over the boundary.
                    renderer.publications_in_context += over;
                }
                let report = machine.run(RunRequest {
                    stop_at: None,
                    event_at: None,
                    instruction_budget: 2_000_000,
                });
                assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
                let progress = renderer.complete(&mut machine, None).unwrap();
                assert_eq!(progress.retired, 0);
                assert_eq!(renderer.publications_in_context, count);
                assert!(renderer.frame.is_none());
                let interior = PhysicalAddress(0x0010_0000 + 2 * (10 * 32 + 10));
                assert_eq!(machine.observe_word(interior), Some(expected));
                assert_eq!(
                    machine.observe_word(PhysicalAddress(0x0010_0000)),
                    Some(0xf801_f801)
                );
            }
        }
    }

    #[test]
    fn publishing_deferred_intensity_draws_preserves_their_pass_boundary() {
        const BASE: usize = 0x0010_0000;
        const INTERIOR_PAIR: usize = 10 * 32 + 10;
        const RECTANGLE: [u32; 2] = [0x3604_0040, 0x0002_0020];

        let first = [
            I8,
            [0x2d00_0000, 0x0008_0080], // 32×32 scissor
            [0x3cff_ffff, 0xfffd_f6fb], // primitive color and alpha
            DEPTH,
            [0x2f00_00f0, 0x000f_0000], // 1-cycle, unblended, no dither
            [0x3a00_0000, 0xa020_00ff], // red a0, green 20
            RECTANGLE,
        ];
        let second = [
            [0x2700_0000, 0],           // SyncPipe
            [0x2f00_00f0, 0xf550_4040], // force blend with framebuffer memory
            [0x3a00_0000, 0x0000_00ff],
            [0x3800_0000, 0], // zero fog alpha selects the framebuffer color
            RECTANGLE,
        ];
        let capture = RdpCapture {
            commands: first
                .into_iter()
                .chain(second)
                .map(Box::<[u32]>::from)
                .collect(),
            submission_boundaries: vec![first.len()],
            incomplete: false,
        };

        let mut renderer = Renderer::new().unwrap();
        renderer
            .rdp
            .rdram()
            .unwrap()
            .write(BASE, &[0; 1024])
            .unwrap();
        renderer.enqueue_capture(&capture).unwrap();
        let mut bytes = [0; 2];
        renderer
            .rdp
            .rdram()
            .unwrap()
            .read(BASE + INTERIOR_PAIR, &mut bytes)
            .unwrap();
        // I8 stores red at even addresses and green at odd addresses. The
        // second pass reloads those actual bytes as its framebuffer colors.
        assert_eq!(bytes, [0xa0, 0x20]);

        // Each further submission blends over the rectangle before it, then
        // draws one below that, so every boundary between them shows.
        const NOP: [u32; 2] = [0, 0];
        let rectangle = |row: u32| [0x3604_0020 + 0x20 * row, 0x0002_0000 + 0x20 * row];
        let blend = |row: u32| {
            let mut list = vec![NOP];
            list.extend(second);
            list[second.len()] = rectangle(row);
            list
        };
        let blend_then_draw = |row, color| {
            let mut list = blend(row - 1);
            list.extend([
                [0x2700_0000, 0],
                first[4],
                [0x3a00_0000, color],
                rectangle(row),
            ]);
            list
        };
        let mut lists = [
            first.to_vec(),
            blend_then_draw(1, 0x1080_00ff),
            blend_then_draw(2, 0x3060_00ff),
            blend(2),
        ];
        lists[0][first.len() - 1] = rectangle(0);
        let read = |renderer: &mut Renderer| {
            let mut bytes = vec![0; 1024];
            let rdram = renderer.rdp.rdram().unwrap();
            rdram.read(BASE, &mut bytes).unwrap();
            bytes
        };
        let mut apart = Renderer::new().unwrap();
        let mut together = Renderer::new().unwrap();
        for renderer in [&mut apart, &mut together] {
            let mut rdram = renderer.rdp.rdram().unwrap();
            rdram.write(BASE, &[0; 1024]).unwrap();
            rdram.finish().unwrap();
        }
        let mut all = RdpCapture {
            submission_boundaries: vec![0],
            ..Default::default()
        };
        for list in &lists {
            let commands = || list.iter().map(|command| &command[..]);
            apart
                .enqueue_capture(&RdpCapture {
                    commands: commands().collect(),
                    ..Default::default()
                })
                .unwrap();
            apart.rdp.flush_commands().unwrap();
            commands().for_each(|command| all.commands.push(command));
            all.submission_boundaries.extend([all.commands.len(); 2]);
        }
        together.enqueue_capture(&all).unwrap();
        let apart = read(&mut apart);
        for (row, pair) in [[0xa0, 0x20], [0x10, 0x80], [0x30, 0x60]]
            .into_iter()
            .enumerate()
        {
            assert_eq!(apart[(8 * row + 2) * 32 + 10..][..2], pair);
        }
        assert!(read(&mut together) == apart);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Passes {
        /// Separate captures with a pass between them.
        Split,
        /// One capture with a submission boundary, under `boundary_flushes`.
        Merged,
        /// One capture and one pass.
        Flattened,
    }

    fn submit_lists(
        renderer: &mut Renderer,
        first: &[[u32; 2]],
        second: &[[u32; 2]],
        mode: Passes,
    ) -> Vec<bool> {
        let commands = |list: &[[u32; 2]]| list.iter().copied().map(Box::<[u32]>::from).collect();
        let mut flushes = Vec::new();
        if mode == Passes::Split {
            for list in [first, second] {
                renderer
                    .enqueue_capture(&RdpCapture {
                        commands: commands(list),
                        ..Default::default()
                    })
                    .unwrap();
                renderer.rdp.flush_commands().unwrap();
            }
        } else {
            let capture = RdpCapture {
                commands: commands(&[first, second].concat()),
                submission_boundaries: if mode == Passes::Merged {
                    vec![first.len()]
                } else {
                    vec![]
                },
                incomplete: false,
            };
            flushes = renderer.mirrors().boundary_flushes(&capture);
            renderer.enqueue_capture(&capture).unwrap();
        }
        flushes
    }

    /// Replay two lists over a 32×32 image. Read back enough for 32-bit
    /// color and adjacent depth, followed by all their hidden values.
    fn replay(
        fill: [u8; 2],
        first: &[[u32; 2]],
        second: &[[u32; 2]],
        mode: Passes,
    ) -> (Vec<u8>, Vec<bool>) {
        const BASE: usize = 0x0010_0000;
        const HALFWORDS: usize = 32 * 32 * 3;
        let mut renderer = Renderer::new().unwrap();
        renderer
            .rdp
            .rdram()
            .unwrap()
            .write(BASE, &fill.repeat(HALFWORDS))
            .unwrap();
        let flushes = submit_lists(&mut renderer, first, second, mode);
        let mut bytes = vec![0; 3 * HALFWORDS];
        let (data, hidden) = bytes.split_at_mut(2 * HALFWORDS);
        renderer.rdp.rdram().unwrap().read(BASE, data).unwrap();
        renderer.rdp.read_hidden_rdram(BASE / 2, hidden).unwrap();
        (bytes, flushes)
    }

    const RGBA16: [u32; 2] = [0x3f10_001f, 0x0010_0000];
    const RGBA32: [u32; 2] = [0x3f18_001f, 0x0010_0000];
    const I8: [u32; 2] = [0x3f08_001f, 0x0010_0000];
    const SCISSOR: [u32; 2] = [0x2d00_0000, 0x0008_0080]; // 32×32
    const PRIMITIVE: [u32; 2] = [0x3cff_ffff, 0xfffd_f6fb]; // primitive color and alpha
    const Z_TEST: [u32; 2] = [0x2f00_00f0, 0x000f_0034]; // 1-cycle, primitive Z, compare and update
    const WHOLE: [u32; 2] = [0x3607_c07c, 0];
    const INTERIOR: [u32; 2] = [0x3604_0040, 0x0002_0020];

    /// Establish depth, then draw a Z-tested blue rectangle.
    fn fill_then_depth_tested(color: [u32; 2], depth: u32) -> [Vec<[u32; 2]>; 2] {
        let first = if color == RGBA16 {
            vec![
                color,
                [0x3e00_0000, depth],
                SCISSOR,
                [0x2f30_0000, 0],           // Fill cycle
                [0x3700_0000, 0xfffc_fffc], // far depth when read as Z
                PRIMITIVE,
                WHOLE,
            ]
        } else {
            // Over far depth, a red draw sets a near Z. With equal bases
            // RGBA32 keeps that Z only within the pass. A reload sees far Z.
            let scissor = if depth == color[1] {
                // Color at pixel p can race a Z read at 2p or 2p+1, even
                // within a single draw. Clip both draws to rows [8, 16).
                // At width 32 this keeps all Z reads below byte 1024 and
                // all color writes at or above it, including the
                // corresponding halfwords in hidden memory.
                [0x2d00_0020, 0x0008_0040]
            } else {
                SCISSOR
            };
            vec![
                color,
                [0x3e00_0000, depth],
                scissor,
                Z_TEST,
                [0x2e00_0000, 0x1000_0000],
                [0x3a00_0000, 0xff00_00ff],
                PRIMITIVE,
                WHOLE,
            ]
        };
        let second = vec![
            [0x2700_0000, 0], // SyncPipe
            PRIMITIVE,
            Z_TEST,
            [0x2e00_0000, 0x4000_0000],
            [0x3a00_0000, 0x0000_ffff], // blue
            INTERIOR,
        ];
        [first, second]
    }

    /// A green draw over coverage that stores no Z, then a decal-compared
    /// blue rectangle. With equal bases, the renderer derives the second
    /// draw's depth from the in-pass color.
    fn coverage_then_decal(depth: u32) -> [Vec<[u32; 2]>; 2] {
        [
            vec![
                RGBA16,
                [0x3e00_0000, depth],
                SCISSOR,
                PRIMITIVE,
                [0x2f00_00f0, 0x000f_0144], // primitive Z, image read, coverage wrap
                [0x2e00_0000, 0],
                [0x3a00_0000, 0x00ff_00ff], // green
                WHOLE,
            ],
            vec![
                [0x2700_0000, 0],
                [0x2f00_00f0, 0x000f_0c14], // primitive Z, decal compare, no update
                [0x2e00_0000, 0x0ffd_0000],
                [0x3a00_0000, 0x0000_ffff],
                INTERIOR,
            ],
        ]
    }

    #[test]
    fn aliased_color_and_depth_keep_their_pass_boundary() {
        // Depth that wraps onto the color image in 4 MiB, depth one byte past
        // it, and depth at the color base, which keeps 32-bit color and
        // depth apart and derives 16-bit depth from color with another DZ.
        let cases = [
            (fill_then_depth_tested(RGBA16, 0x0050_0000), [0, 0], 2),
            (fill_then_depth_tested(RGBA16, 0x0010_0001), [0, 0], 2),
            (fill_then_depth_tested(RGBA32, 0x0010_0000), [0xff, 0xff], 4),
            (coverage_then_decal(0x0010_0000), [0, 1], 2),
        ];
        for (index, ([first, second], fill, bytes)) in cases.into_iter().enumerate() {
            let run = |mode| replay(fill, &first, &second, mode);
            let (split, _) = run(Passes::Split);
            let (flattened, _) = run(Passes::Flattened);
            let (merged, flushes) = run(Passes::Merged);
            let start = (10 * 32 + 10) * bytes;
            let pixel = start..start + bytes;
            if bytes == 4 {
                // Equal-base RGBA32. At both even and odd pixels the
                // farther blue draw must lose to retained Z and win after
                // a reload. Both colors have full coverage (7 << 5).
                for offset in [start, start + bytes] {
                    assert_eq!(flattened[offset..offset + bytes], [0xff, 0, 0, 0xe0]);
                    assert_eq!(split[offset..offset + bytes], [0, 0, 0xff, 0xe0]);
                }
            }
            assert_ne!(
                flattened[pixel.clone()],
                split[pixel],
                "case {index} needs a pass boundary"
            );
            assert_eq!(merged, split, "case {index}");
            assert_eq!(flushes, [true], "case {index}");
        }
    }

    #[test]
    fn separate_rgba_images_share_a_pass() {
        for ([first, second], fill) in [
            (fill_then_depth_tested(RGBA16, 0x0020_0000), [0, 0]),
            (coverage_then_decal(0x0020_0000), [0, 1]),
            (fill_then_depth_tested(RGBA32, 0x0020_0000), [0xff, 0xff]),
        ] {
            let (split, _) = replay(fill, &first, &second, Passes::Split);
            let (merged, flushes) = replay(fill, &first, &second, Passes::Merged);
            assert_eq!(merged, split);
            assert_eq!(flushes, [false]);
        }
    }

    #[test]
    fn intensity_draws_join_a_pass_unless_they_read_its_color() {
        let depth = I8[1] + 32 * 32;
        let [first, mut second] = fill_then_depth_tested(I8, depth);
        second[3][1] = 0x0800_0000; // nearer than the first draw
        second[4][1] = 0x4181_00ff; // odd pixels store green
        let run = |second: &[[u32; 2]], mode| replay([0xff; 2], &first, second, mode);
        let (split, _) = run(&second, Passes::Split);
        // The first draw stores red, then green, and both leave Z.
        assert_eq!(split[..2], [0xff, 0]);
        assert_eq!(split[10 * 32 + 10..][..2], [0x41, 0x81]);
        assert_ne!(split[32 * 32 + 2 * (10 * 32 + 10)..][..2], [0xff; 2]);
        let (merged, flushes) = run(&second, Passes::Merged);
        assert!(merged == split);
        assert_eq!(flushes, [false]);

        // Memory color as either color input of either cycle.
        for shift in [30, 28, 22, 20] {
            let mut second = second.clone();
            second[2][1] |= 1 << shift;
            let (split, _) = run(&second, Passes::Split);
            let (merged, flushes) = run(&second, Passes::Merged);
            assert!(merged == split);
            assert_eq!(flushes, [true], "blender input at bit {shift}");
        }
        // A draw before the boundary may read: it saw no other submission's.
        let mut first = first.clone();
        first[3][1] |= 1 << 30;
        let (split, _) = replay([0xff; 2], &first, &second, Passes::Split);
        let (merged, flushes) = replay([0xff; 2], &first, &second, Passes::Merged);
        assert!(merged == split);
        assert_eq!(flushes, [false]);
    }

    #[test]
    fn adjacent_color_and_depth_match_a_reload_including_hidden_bits() {
        for (color, bytes) in [(RGBA16, 2), (RGBA32, 4)] {
            let depth = 32 * 32 * bytes;
            let [first, second] = fill_then_depth_tested(color, color[1] + depth as u32);
            // Start at far Z. Both the color and depth of an interior
            // pixel must have changed in the split control.
            let run = |mode| replay([0xff; 2], &first, &second, mode);
            let (split, _) = run(Passes::Split);
            let pixel = 10 * 32 + 10;
            let z = depth + pixel * 2;
            assert_ne!(split[pixel * bytes..][..2], [0xff; 2]);
            assert_ne!(split[z..][..2], [0xff; 2]);

            let (merged, flushes) = run(Passes::Merged);
            assert_eq!(merged, split);
            assert_eq!(flushes, [false]);
        }
    }

    #[test]
    fn pass_overlap_stops_at_the_exclusive_scissor_edge() {
        // The 320×240 RGBA16 image ends exactly at the RDRAM wrap.
        // Depth at zero starts on the next line.
        let mirrors = Mirrors::new(RDRAM);
        let color = [COLOR_16[0], RDRAM as u32 - 153_600];
        let partial = [SCISSOR_240[0], SCISSOR_240[1] + 1];
        let split = |depth, scissor: [u32; 2], draw: &[u32]| {
            let depth = [DEPTH[0], depth];
            let list = [&color[..], &depth, &SCISSOR_240, &FILL, &scissor, draw];
            mirrors.boundary_flushes(&RdpCapture {
                commands: list.into_iter().map(Box::from).collect(),
                submission_boundaries: vec![4],
                incomplete: false,
            })
        };
        assert_eq!(split(0, SCISSOR_240, &FILL), [false]);
        // A quarter line in the second submission or a single shared
        // halfword is enough to require the boundary.
        assert_eq!(split(0, partial, &FILL), [true]);
        assert_eq!(split(RDRAM as u32 - 2, SCISSOR_240, &FILL), [true]);

        // Even a triangle with no spans contributes to the height used
        // for tile initialization. YL = 240.25, YH = 241.
        let inverted = [0x0800_03c1, 0x0000_03c4, 0, 0, 0, 0, 0, 0];
        assert_eq!(split(0, partial, &inverted), [true]);
    }

    #[test]
    fn a_tall_earlier_draw_cannot_change_offset_texture_feedback() {
        const COLOR: u32 = 0x10_0000;
        const LOADED: usize = COLOR as usize + 8192;
        let run = |(image, rows): (u32, u32), depth, tile: u32, load, mode| {
            let first = [
                [image, COLOR],
                [0x3e00_0000, depth],
                [0x2d00_0000, 0x0020_0000 + 4 * rows],
                [0x2f30_0000, 0], // Fill, Z disabled
                [0x3700_0000, 0xfffc_fffc],
                [0x361f_c000 + 4 * (rows - 1), 0],
            ];
            let second = [
                [0x2700_0000, 0],
                PRIMITIVE,
                Z_TEST,
                [0x2e00_0000, 0x4000_0000],
                [0x3a00_0000, 0x0000_ffff],
                [0x3610_0020, 0], // blue with Z update, rows 0..8
                [0x3d10_007f, COLOR + 4096],
                [0x3510_0200 | tile, 0],
                load,
            ];
            let mut renderer = Renderer::new().unwrap();
            renderer
                .rdp
                .rdram()
                .unwrap()
                .write(depth as usize, &[0xff; 8 * 256])
                .unwrap();
            submit_lists(&mut renderer, &first, &second, mode);
            let mut z = [0; 8];
            renderer.rdp.rdram().unwrap().read(LOADED, &mut z).unwrap();
            let tmem = renderer.rdp.tmem().unwrap();
            let start = tile as usize * 8;
            (z, tmem[start..start + 8].to_vec())
        };
        // The load starts on the page after the first fill. Its declared
        // base is inside that fill but outside the second draw. Keeping the
        // fill in the same pass forces a flush before the load, exposing the
        // new Z. Check both adjacent images and one row of separation.
        const RGBA16: (u32, u32) = (0x3f10_007f, 30); // width 128, rows
        const I8: (u32, u32) = (0x3f08_007f, 64);
        for (image, depth, tile, load) in [
            (RGBA16, 30 * 256, 0, [0x3400_0040, 0x0000_c040]), // Load Tile, (0, 16)
            (RGBA16, 31 * 256, 0, [0x3380_0000, 0x0080_3000]), // Load Block, texels 2048..=2051
            (RGBA16, 31 * 256, 0x100, [0x3000_0040, 0x0000_c040]), // Load TLUT, (0, 16)
            (I8, 64 * 128, 0, [0x3400_0040, 0x0000_c040]),     // Load Tile, (0, 16)
        ] {
            let draw = |mode| run(image, COLOR + depth, tile, load, mode);
            let split = draw(Passes::Split);
            assert_ne!(split.0, [0xff; 8]);
            assert_eq!(split.1, [0xff; 8]);
            let flat = draw(Passes::Flattened);
            assert_eq!(flat.0, split.0);
            assert_ne!(flat.1, split.1);
            assert_eq!(draw(Passes::Merged), split);
        }
    }

    #[test]
    fn texture_loads_keep_a_boundary_only_when_they_can_read_a_pass() {
        // A 128-pixel RGBA16 color image and its depth. The draw in the
        // first submission makes every pass 30 lines tall, so each image
        // reaches 7,680 bytes from its base. The second submission's own
        // draw covers only 8 lines.
        const COLOR: u32 = 0x10_0000;
        const DEPTH: u32 = 0x20_0000;
        const REACH: u32 = 128 * 30 * 2;
        // Load Block of texels 0..=3 reads one doubleword.
        const READ: u32 = 8;
        let mirrors = Mirrors::new(RDRAM);
        let flushes = |texture: Option<u32>| {
            let mut second = vec![[0x3610_0020, 0]];
            second.extend(texture.map(|base| [0x3d10_007f, base]));
            second.extend([[0x3510_0200, 0], [0x3300_0000, 0x0000_3000]]);
            let first = [
                [0x3f10_007f, COLOR],
                [0x3e00_0000, DEPTH],
                [0x2d00_0000, 0x0020_0078],
                [0x2f30_0000, 0],
                [0x361f_c074, 0],
            ];
            let commands = first.iter().chain(&second).copied().map(Box::<[u32]>::from);
            mirrors.boundary_flushes(&RdpCapture {
                commands: commands.collect(),
                submission_boundaries: vec![first.len()],
                incomplete: false,
            })
        };
        // A read that ends at either base or starts on the page after either
        // reach misses the pass. Any shared byte, below the second draw's own
        // lines or not, keeps the boundary.
        for (texture, seal) in [
            (COLOR - READ, false),
            (COLOR - READ + 1, true),
            (COLOR + 8 * 256, true),
            (COLOR + REACH - 8, true),
            (COLOR + REACH.next_multiple_of(4096), false),
            (DEPTH - READ + 1, true),
            (DEPTH + REACH - 8, true),
            (DEPTH + REACH.next_multiple_of(4096), false),
            (0x30_0000, false),
        ] {
            assert_eq!(flushes(Some(texture)), [seal], "texture {texture:#x}");
        }
        // Without a texture image in the capture the boundary stays.
        assert_eq!(flushes(None), [true]);
    }

    #[test]
    fn a_load_of_an_earlier_draw_keeps_the_boundary() {
        // The second submission loads row 8 of the first one's draw through
        // a base 16 rows before the image, which the renderer does not
        // recognize as its own output. The load needs no draw after it.
        const COLOR: u32 = 0x10_0000;
        let first = [
            [0x3f10_003f, COLOR], // RGBA16, width 64
            [0x3e00_0000, 0x20_0000],
            [0x2d00_0000, 0x0010_0100],
            [0x2f30_0000, 0], // Fill, Z disabled
            [0x3700_0000, 0xfffc_fffc],
            [0x360f_c07c, 0], // rows 0..32
        ];
        let load = |row: u32| {
            [
                [0x3d10_003f, COLOR - 16 * 128],
                [0x3510_0200, 0],
                [0x3400_0000 | (row * 4), 0x0000_c000 | (row * 4)],
            ]
        };
        let run = |second: &[[u32; 2]], mode| {
            let mut renderer = Renderer::new().unwrap();
            let flushes = submit_lists(&mut renderer, &first, second, mode);
            (renderer.rdp.tmem().unwrap()[..8].to_vec(), flushes)
        };
        let drawn = load(24);
        let split = run(&drawn, Passes::Split).0;
        assert_eq!(split, [0xff, 0xfc, 0xff, 0xfc, 0xff, 0xfc, 0xff, 0xfc]);
        assert_ne!(run(&drawn, Passes::Flattened).0, split);
        assert_eq!(run(&drawn, Passes::Merged), (split.clone(), vec![true]));
        // An image change ends the pass after the load, which is too late.
        let mut other = drawn.to_vec();
        other.extend([[0x3f10_003f, 0x30_0000], [0x360f_c07c, 0]]);
        assert_eq!(run(&other, Passes::Merged), (split, vec![true]));
        // The page after the last row the draw reaches is not its output.
        assert_eq!(run(&load(16 + 32), Passes::Merged).1, [false]);
    }

    #[test]
    fn loads_of_earlier_draws_match_separate_publications() {
        const COLOR: u32 = 0x10_0000;
        const DEPTH: u32 = 0x20_0000;
        let fill =
            |color: u32, last_row: u32| [[0x3700_0000, color], [0x360f_c000 | (last_row << 2), 0]];
        // Load four texels of a row of an RGBA16 image, 64 wide, through a
        // base 16 rows before it, which the renderer does not recognize.
        let texture = |image: u32| [[0x3d10_003f, image - 16 * 128]];
        let load = |row: u32| [[0x3400_0000 | (row * 4), 0x0000_c000 | (row * 4)]];
        let images = [
            [0x3f10_003f, COLOR],
            [0x3e00_0000, DEPTH],
            [0x2d00_0000, 0x0010_0100],
            [0x2f30_0000, 0], // Fill, Z disabled
            [0x3510_0200, 0],
        ];
        let draw_with_depth = [
            [0x2700_0000, 0],
            PRIMITIVE,
            Z_TEST,
            [0x2e00_0000, 0x4000_0000],
            [0x360f_c07c, 0], // rows 0..32
        ];
        let near = texture(COLOR);
        let cases = [
            // The image was set in an earlier publication.
            (
                "earlier texture",
                [&images[..], &near].concat(),
                vec![fill(0xfffc_fffc, 31).to_vec(), load(24).to_vec()],
            ),
            // The loaded page is only in the first of two draws. Each page
            // holds 32 rows.
            (
                "older draw",
                images.to_vec(),
                vec![
                    fill(0xfffc_fffc, 63).to_vec(),
                    fill(0x07c0_07c0, 15).to_vec(),
                    [near, load(16 + 40)].concat(),
                ],
            ),
            // The same draw again, in another color.
            (
                "repeated draw",
                images.to_vec(),
                vec![
                    fill(0xfffc_fffc, 31).to_vec(),
                    [near, load(24)].concat(),
                    fill(0x07c0_07c0, 31).to_vec(),
                    load(24).to_vec(),
                ],
            ),
            (
                "depth",
                images.to_vec(),
                vec![
                    draw_with_depth.to_vec(),
                    [texture(DEPTH), load(24)].concat(),
                ],
            ),
        ];
        for (name, before, submissions) in cases {
            let run = |merged: bool| {
                let mut renderer = Renderer::new().unwrap();
                let mut rdram = renderer.rdp.rdram().unwrap();
                rdram.write(DEPTH as usize, &[0xff; 32 * 128]).unwrap();
                rdram.finish().unwrap();
                let mut publish = |lists: &[Vec<[u32; 2]>]| {
                    let mut capture = RdpCapture::default();
                    for list in lists {
                        if !capture.commands.is_empty() {
                            capture.submission_boundaries.push(capture.commands.len());
                        }
                        for command in list {
                            capture.commands.push(command);
                        }
                    }
                    renderer.enqueue_capture(&capture).unwrap();
                    renderer.rdp.flush_commands().unwrap();
                };
                publish(std::slice::from_ref(&before));
                if merged {
                    publish(&submissions);
                } else {
                    submissions
                        .iter()
                        .for_each(|list| publish(std::slice::from_ref(list)));
                }
                renderer.rdp.tmem().unwrap()[..8].to_vec()
            };
            let split = run(false);
            assert!(
                split.iter().any(|&byte| byte != 0 && byte != 0xff),
                "{name}"
            );
            assert_eq!(run(true), split, "{name}");
        }
    }

    #[test]
    fn boundaries_remember_every_draw_that_a_load_can_still_read() {
        const COLOR: u32 = 0x10_0000;
        let images = [
            [0x3f10_003f, COLOR], // RGBA16, width 64: 32 rows a page
            [0x3e00_0000, 0x20_0000],
            [0x2d00_0000, 0x0010_0200],
            [0x2f30_0000, 0], // Fill, Z disabled
            [0x3510_0200, 0],
        ];
        let draw = |first: u32, last: u32| [[0x360f_c000 | (last << 2), first << 2]];
        let load = |address: u32| [[0x3d10_003f, address], [0x3400_0000, 0x0000_c000]];
        let page = |page: u32| COLOR + page * 4096;
        let mirrors = Mirrors::new(RDRAM);
        let flushes = |submissions: &[Vec<[u32; 2]>]| {
            let mut commands = images.to_vec();
            let mut boundaries = Vec::new();
            for (index, submission) in submissions.iter().enumerate() {
                if index > 0 {
                    boundaries.push(commands.len());
                }
                commands.extend(submission);
            }
            mirrors.boundary_flushes(&RdpCapture {
                commands: commands.into_iter().map(Box::<[u32]>::from).collect(),
                submission_boundaries: boundaries,
                incomplete: false,
            })
        };
        let first = draw(0, 31).to_vec();
        // A load that misses the draw leaves it for the next one.
        let misses_first = [load(0x30_0000), load(page(0))].concat();
        assert_eq!(flushes(&[first.clone(), misses_first]), [true]);
        // A boundary covers what came before it, not its own submission.
        let draws_too = [&draw(32, 63)[..], &load(page(0))].concat();
        for (later, seal) in [(1, true), (0, false)] {
            assert_eq!(
                flushes(&[first.clone(), draws_too.clone(), load(page(later)).to_vec()]),
                [true, seal],
                "page {later}"
            );
        }
        // An address above the RDRAM size reads the same page.
        let alias = load(page(0) + RDRAM as u32).to_vec();
        assert_eq!(flushes(&[first, alias]), [true]);
    }

    #[test]
    fn load_reads_wrap_with_both_images() {
        // RGBA32 color, 64 pixels wide and 4 lines tall, reaches 1,024
        // bytes. Its base sits 512 bytes below the end of RDRAM, so the
        // reach continues from address 0. Depth starts at 0x1000.
        let images = PassImages {
            color: (RDRAM - 512) as u32 | 2,
            width: 64,
            format: PassFormat::Rgba32,
            depth: 0x1000,
        };
        let may_read = |address: u64, bytes| images.may_read((address, bytes), 4, RDRAM);
        assert!(may_read(0x1f8, 8));
        assert!(!may_read(0x200, 8));
        assert!(may_read(RDRAM as u64 - 8, 8));
        assert!(!may_read(RDRAM as u64 - 520, 8));
        // A read address above the RDRAM size aliases the depth image.
        assert!(may_read(2 * RDRAM as u64 + 0x1000 + 504, 8));
        assert!(!may_read(0x1200, 8));
        assert!(may_read(0x1000 - 8, 16));
    }

    #[test]
    fn a_far_load_cannot_hide_a_later_load_of_the_own_draw() {
        // Earlier uploads fill paraLLEl-RDP's TMEM upload queue, so a far
        // load in the second submission ends a merged pass before a load
        // of the depth that submission just wrote. A split pass has room
        // and reads the old depth. Both loads keep the boundary.
        const COLOR: u32 = 0x10_0000;
        const DEPTH: u32 = COLOR + 0x4000;
        const FAR: u32 = 0x30_0000;
        let block = [0x3300_0000, 0x0000_3000]; // Load Block, texels 0..=3
        let mut first = vec![
            [0x3f10_007f, COLOR], // RGBA16, width 128
            [0x3e00_0000, DEPTH],
            [0x2d00_0000, 0x0020_0078], // 128×30
            [0x3d10_007f, FAR],
            [0x3510_0200, 0],
        ];
        first.extend([block; 254]);
        first.extend([
            [0x2f30_0000, 0], // Fill, Z disabled
            [0x3700_0000, 0xfffc_fffc],
            [0x361f_c074, 0],
        ]);
        let second = [
            [0x2700_0000, 0],
            PRIMITIVE,
            Z_TEST,
            [0x2e00_0000, 0x4000_0000],
            [0x3a00_0000, 0x0000_ffff],
            [0x3610_0020, 0], // Z update, rows 0..8
            block,
            [0x3d10_007f, DEPTH - 256],
            [0x3400_0004, 0x0000_c004], // Load Tile of line 1, depth line 0
        ];
        let run = |mode| {
            let mut renderer = Renderer::new().unwrap();
            let mut rdram = renderer.rdp.rdram().unwrap();
            rdram.write(DEPTH as usize, &[0xff; 8 * 256]).unwrap();
            rdram.finish().unwrap();
            let flushes = submit_lists(&mut renderer, &first, &second, mode);
            (renderer.rdp.tmem().unwrap()[..8].to_vec(), flushes)
        };
        let (split, _) = run(Passes::Split);
        assert_eq!(split, [0xff; 8]);
        assert_eq!(run(Passes::Merged), (split, vec![true]));
    }

    #[test]
    fn a_load_beyond_every_pass_shares_it() {
        const COLOR: u32 = 0x10_0000;
        const DEPTH: u32 = 0x20_0000;
        const TEXTURE: usize = 0x30_0000;
        let texels: Vec<u8> = (1..=8).collect();
        let first = [
            [0x3f10_007f, COLOR], // RGBA16, width 128
            [0x3e00_0000, DEPTH],
            [0x2d00_0000, 0x0020_0078], // 128×30
            [0x2f30_0000, 0],           // Fill, Z disabled
            [0x3700_0000, 0xfffc_fffc],
            [0x361f_c074, 0],
        ];
        let second = [
            [0x2700_0000, 0],
            PRIMITIVE,
            Z_TEST,
            [0x2e00_0000, 0x4000_0000],
            [0x3a00_0000, 0x0000_ffff],
            [0x3610_0020, 0], // blue with Z update, rows 0..8
            [0x3d10_007f, TEXTURE as u32],
            [0x3510_0200, 0],
            [0x3300_0000, 0x0000_3000], // Load Block, texels 0..=3
        ];
        let run = |mode| {
            let mut renderer = Renderer::new().unwrap();
            let mut rdram = renderer.rdp.rdram().unwrap();
            rdram.write(DEPTH as usize, &[0xff; 8 * 256]).unwrap();
            rdram.write(TEXTURE, &texels).unwrap();
            rdram.finish().unwrap();
            let flushes = submit_lists(&mut renderer, &first, &second, mode);
            let mut image = vec![0; 8 * 256];
            let mut z = vec![0; 8 * 256];
            let rdram = renderer.rdp.rdram().unwrap();
            rdram.read(COLOR as usize, &mut image).unwrap();
            rdram.read(DEPTH as usize, &mut z).unwrap();
            rdram.finish().unwrap();
            let tmem = renderer.rdp.tmem().unwrap()[..8].to_vec();
            (image, z, tmem, flushes)
        };
        let (image, z, tmem, _) = run(Passes::Split);
        assert_ne!(z, [0xff; 8 * 256]);
        assert_eq!(tmem, texels);
        let merged = run(Passes::Merged);
        assert_eq!(merged.3, [false]);
        assert_eq!((merged.0, merged.1, merged.2), (image, z, tmem));
    }

    #[test]
    fn repeated_boundaries_all_take_effect() {
        // IA88 color needs every boundary, including a repeated one and the
        // one after it.
        let images = [
            [0x3f70_001f, 0x0010_0000],
            [0x3e00_0000, 0x0020_0000],
            SCISSOR,
            PRIMITIVE,
            Z_TEST,
        ];
        let commands: Vec<Box<[u32]>> = [&images[..], &[INTERIOR, INTERIOR]]
            .concat()
            .into_iter()
            .map(Box::<[u32]>::from)
            .collect();
        let mirrors = Mirrors::new(RDRAM);
        let flushes = mirrors.boundary_flushes(&RdpCapture {
            commands: commands.iter().collect(),
            submission_boundaries: vec![5, 5, 6],
            incomplete: false,
        });
        assert_eq!(flushes, [true, true, true]);
    }

    #[test]
    fn deferred_publication_keeps_the_blank_field_budget() {
        use crate::{CartridgeField, CartridgeSession};
        use pinch64_core::ControllerState;

        const FILL_RED: [u32; 2] = [0x3700_0000, 0xf801_f801];
        const DRAW: [u32; 2] = [0x3601_c01c, 0];
        const FIRST_COMMAND: u32 = 0xb00;
        let list = [
            [0x3f10_001f, 0x0010_0000], // RGBA16, width 32
            DEPTH,
            [0x2d00_0000, 0x0008_0080],
            [0x2f30_0000, 0], // Fill cycle
            FILL_RED,
            DRAW,
        ];
        let store = |words: &mut Vec<u32>, offset: u32, value: u32| {
            words.extend([
                0x3c09_0000 | (value >> 16),
                0x3529_0000 | (value & 0xffff),
                0xad09_0000 | offset,
            ]);
        };
        let make_rom = |nop| {
            let mut words = vec![
                0x4080_6000, // mtc0 zero, Status: use the kernel exception vector
                0x3c0a_a010, // t2 is the uncached color image
                0x3c08_a000, // t0 is uncached RDRAM
            ];
            for (address, instruction) in [
                (0x180, 0x8d42_0000), // First handler instruction reads the draw.
                (0x184, 0x2610_0001), // Loop with observable guest retirement.
                (0x188, 0x1000_fffe),
                (0x18c, 0),
            ] {
                store(&mut words, address, instruction);
            }
            words.push(0x3c08_a440); // VI
            store(&mut words, 0, 0); // Blank video reaches the request budget.
            words.push(0x3c08_a410); // DPC
            store(&mut words, 0, FIRST_COMMAND);
            store(&mut words, 4, FIRST_COMMAND + 8 * list.len() as u32);
            if nop {
                words.push(0);
            }
            words.push(0x0000_000c); // syscall
            words.resize((FIRST_COMMAND as usize - 0x400) / 4, 0);
            words.extend(list.into_iter().flatten());
            let mut rom =
                include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
                    .to_vec();
            rom[0x10..0x14].copy_from_slice(&(4 * words.len() as u32).to_be_bytes());
            rom.extend(words.into_iter().flat_map(u32::to_be_bytes));
            rom
        };

        let run = |rom, defer| {
            let mut session = CartridgeSession::boot(rom, None).unwrap();
            let mut renderer = Renderer::new().unwrap();
            renderer.defer = defer;
            assert!(session.attach_renderer(renderer));
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::NoField
            );
            assert_eq!(
                session.machine().observe_cpu().register(2).unwrap() as u32,
                0xf801_f801
            );
            session.machine().state_digest()
        };
        for nop in [true, false] {
            let rom = make_rom(nop);
            assert_eq!(
                run(rom.clone(), false),
                run(rom, true),
                "NOP after draw: {nop}"
            );
        }
    }

    /// What the guest of [`multi_submission_rom`] does in each iteration
    /// before its last list.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Touches {
        /// It leaves the drawing alone, so all of it can stay deferred until
        /// a field starts.
        Nothing,
        /// It reads what was drawn.
        Copy,
        /// It changes what was loaded.
        Texels,
    }

    /// A guest that draws every iteration in several submissions: color and
    /// depth fills, a Z-tested rectangle, part of the rectangle loaded
    /// through a texture base before the image and copied onto the fill, and
    /// a full sync. Before the sync, the CPU reads the still deferred copy;
    /// afterwards it changes the next fill and rectangle colors. Batching
    /// thus meets texture feedback, which needs its own pass, and a CPU read,
    /// which needs a publication.
    /// The guest waits for each pending DPC start like on hardware, though
    /// the modeled RDP completes each list at its submission.
    ///
    /// `touches` says what the CPU does while the copy is still deferred.
    fn multi_submission_rom(touches: Touches) -> Vec<u8> {
        const FB: u32 = 0x0010_0000;
        const TEXTURE: u32 = 0x0018_0000;
        const Z: u32 = 0x0012_0000;
        const LISTS: u32 = 0x1000;
        let color_image = |address| [0x3f10_003f, address]; // RGBA16, width 64
        let source = match touches {
            Touches::Texels => TEXTURE,
            _ => FB - 0x800, // 16 rows before the image
        };
        let lists: [Vec<[u32; 2]>; 4] = [
            vec![
                [0x2700_0000, 0],           // SyncPipe
                [0x2d00_0000, 0x0010_0100], // 64×64 scissor
                [0x2f30_0000, 0],           // Fill cycle
                color_image(Z),
                [0x3700_0000, 0xfffc_fffc],
                [0x360f_c0fc, 0],
                color_image(FB),
                [0x3e00_0000, Z],
                [0x3700_0000, 0x0843_0843], // changed by the CPU each iteration
                [0x360f_c0fc, 0],
            ],
            vec![
                [0x2700_0000, 0],
                [0x3cff_ffff, 0xfffd_f6fb], // primitive color and alpha
                [0x2f00_00f0, 0x000f_0034], // 1-cycle, primitive Z, compare and update
                [0x2e00_0000, 0x4000_0000],
                [0x3a00_0000, 0x00ff_00ff], // starts green; the CPU changes it each iteration
                [0x360a_00a0, 0x0002_0020],
            ],
            vec![
                [0x2700_0000, 0],
                [0x2600_0000, 0],           // SyncLoad
                [0x3d10_003f, source],      // RGBA16, width 64
                [0x3510_0800, 0],           // tile 0, four-word lines
                [0x3405_0090, 0x0008_c0cc], // texels 20..=35 of image rows 20..=35, in the rectangle
                [0x2f20_0000, 0],           // Copy cycle
                [0x2403_c0fc, 0x0000_00c0], // to columns 0..=15 of rows 48..=63
                [0x0280_0480, 0x1000_0400],
            ],
            vec![[0x2900_0000, 0]], // SyncFull
        ];
        let mut code = Vec::new();
        let store = |code: &mut Vec<u32>, offset: u32, value: u32| {
            code.extend([
                0x3c09_0000 | (value >> 16),    // lui t1
                0x3529_0000 | (value & 0xffff), // ori t1, t1
                0xad09_0000 | offset,           // sw t1, offset(t0)
            ]);
        };
        code.push(0x3c08_a440); // lui t0, VI
        for (offset, value) in [
            (0x04, FB),
            (0x08, 64),
            (0x14, 0x03e5_2239),
            (0x18, 0x0000_020d),
            (0x1c, 0x0000_0c15),
            (0x20, 0x0c15_0c15),
            (0x24, 0x006c_02ec),
            (0x28, 0x0025_01ff),
            (0x2c, 0x000e_0204),
            (0x30, 0x066), // 64 of 640 pixels
            (0x34, 0x111), // 64 of 240 lines
            (0x00, 0x3302),
        ] {
            store(&mut code, offset, value);
        }
        let fill_color = LISTS + 8 * 8 + 4;
        let primitive_color = LISTS + 0x100 + 4 * 8 + 4;
        let looped = code.len();
        code.push(0x3c08_a410); // lui t0, DPC
        code.push(0x3c0a_a010); // lui t2, uncached FB
        let mut address = LISTS;
        for (index, list) in lists.iter().enumerate() {
            match touches {
                Touches::Copy if index == 3 => code.push(0x8d42_1908), // lw v0, texels at (4, 50)
                Touches::Texels if index == 3 => code.extend([
                    0x3c0b_a018, // lui t3, uncached TEXTURE
                    0x8d6c_1228, // lw t4, texels (20, 36) and (21, 36)
                    0x258c_0842, // addiu t4, t4, 0x0842
                    0xad6c_1228, // sw t4, the same
                ]),
                _ => {}
            }
            // Wait while a start address is still pending, as on hardware.
            code.extend([
                0x8d09_000c, // lw t1, DPC_STATUS
                0x3129_0400, // andi t1, t1, START_VALID
                0x1520_fffd, // bnez t1, back to the load
                0,
            ]);
            store(&mut code, 0x00, address);
            address += 8 * list.len() as u32;
            store(&mut code, 0x04, address);
            address = address.next_multiple_of(0x100);
        }
        code.extend([
            0x3c0b_a000,                   // lui t3, uncached RDRAM
            0x8d6c_0000 | fill_color,      // lw t4, the fill color
            0x258c_0842,                   // addiu t4, t4, 0x0842
            0xad6c_0000 | fill_color,      // sw t4, the fill color
            0x8d6c_0000 | primitive_color, // lw t4, the primitive color
            0x3c01_0001,                   // lui at, 0x0001
            0x3421_0100,                   // ori at, at, 0x0100
            0x0181_6021,                   // addu t4, t4, at
            0xad6c_0000 | primitive_color, // sw t4, the primitive color
        ]);
        // Pace the iterations to dozens per field, or with texels to less
        // than one. Then fields start with nothing left to draw.
        code.extend([
            match touches {
                Touches::Texels => 0x3c0d_0008, // lui t5, 0x0008
                _ => 0x240d_2000,               // addiu t5, zero, 0x2000
            },
            0x25ad_ffff, // addiu t5, t5, -1
            0x15a0_fffe, // bnez t5, back
            0,
        ]);
        let back = looped as i32 - code.len() as i32 - 1;
        code.extend([0x1000_0000 | (back as u32 & 0xffff), 0]); // b loop
        let mut payload = code;
        let mut address = LISTS;
        for list in &lists {
            payload.resize((address as usize - 0x400) / 4, 0);
            payload.extend(list.iter().flatten());
            address = (address + 8 * list.len() as u32).next_multiple_of(0x100);
        }
        let mut rom =
            include_bytes!("../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64").to_vec();
        rom[0x10..0x14].copy_from_slice(&(4 * payload.len() as u32).to_be_bytes());
        rom.extend(payload.into_iter().flat_map(u32::to_be_bytes));
        rom
    }

    #[test]
    fn pending_pictures_change_neither_the_pixels_nor_the_guest() {
        use crate::CartridgeSession;
        use pinch64_core::ControllerState;

        for touches in [Touches::Copy, Touches::Nothing, Touches::Texels] {
            let rom = multi_submission_rom(touches);
            let run = |pending: bool| {
                let mut session = CartridgeSession::boot(rom.clone(), None).unwrap();
                // Changes a pixel of the drawing before each request.
                let cheat = crate::cheats::Cheats::parse("81100108 1234", RDRAM);
                session.set_cheats(Some(cheat.unwrap()));
                session.set_pending_pictures(pending);
                let mut renderer = Renderer::new().unwrap();
                renderer.defer = true;
                assert!(session.attach_renderer(renderer));
                let mut fields = Vec::new();
                let mut pictures = Vec::new();
                let mut drawing = 0;
                let mut kept = None;
                for index in 0..8 {
                    assert!(session.apply_cheats().stores <= 1);
                    fields.push((
                        session.run_field(ControllerState::default()),
                        session.machine().observe_cpu().time,
                    ));
                    // Turning pictures off for a field must not disturb the next.
                    session.set_pictures(index != 4);
                    pictures.push(session.take_pending_frame());
                    drawing += u32::from(session.machine().rdp_output_sent());
                    if index == 3 {
                        kept = session.snapshot();
                        assert!(kept.is_some());
                    }
                    if index == 6 {
                        // Restored over drawing that is still in progress.
                        session.restore(kept.as_ref().unwrap()).unwrap();
                    }
                }
                assert!(pending || drawing == 0);
                assert!(!pending || touches != Touches::Nothing || drawing >= 4);
                session.finish_drawing();
                let digest = session.machine().state_digest();
                // The pictures outlive the session and finish out of order.
                drop(session);
                let mut pictures: Vec<_> = pictures
                    .into_iter()
                    .rev()
                    .map(|picture| picture.map(|picture| picture.finish().unwrap()))
                    .filter(|picture| picture.as_ref().is_none_or(|p| !p.rgba.is_empty()))
                    .collect();
                pictures.reverse();
                (fields, digest, pictures)
            };
            let waited = run(false);
            assert!(waited.2.iter().flatten().count() >= 4);
            assert!(run(true) == waited, "{touches:?}");
        }
    }

    /// Run fields until one ends with its drawing still in progress.
    fn run_until_sent(session: &mut crate::CartridgeSession) {
        for _ in 0..8 {
            session.run_field(pinch64_core::ControllerState::default());
            if session.machine().rdp_output_sent() {
                return;
            }
        }
        panic!("no field was sent");
    }

    #[test]
    fn a_frontend_device_draws_the_same_fields_without_waiting() {
        use crate::CartridgeSession;
        use pinch64_core::ControllerState;
        use pinch64_rdp::test_support::TestFrontend;

        for touches in [Touches::Copy, Touches::Nothing, Touches::Texels] {
            let rom = multi_submission_rom(touches);
            let run = |frontend: Option<&TestFrontend>| {
                let mut session = CartridgeSession::boot(rom.clone(), None).unwrap();
                let device = frontend.map_or(RdpDevice::Own, TestFrontend::device);
                let mut renderer = Renderer::on_device(device, false).unwrap();
                renderer.defer = true;
                assert!(session.attach_renderer(renderer));
                let mut fields = Vec::new();
                let mut drawing = 0;
                let mut kept = None;
                for index in 0..10 {
                    // A field without a picture must not disturb the next.
                    session.set_pictures(index != 4);
                    let field = session.run_field(ControllerState::default());
                    if frontend.is_some() && session.machine().rdp_output_sent() {
                        // The request didn't wait for its last drawing. A
                        // mirror of RDRAM is read back at once.
                        let rdp = session.renderer().unwrap().rdp();
                        assert_eq!(
                            TestFrontend::drawing_unwaited(rdp),
                            rdp.device().rdram_imported
                        );
                        drawing += 1;
                    }
                    let picture = if frontend.is_some() {
                        session.deliver_image().map(|image| {
                            let mut held = session.retain_delivered_image().unwrap();
                            TestFrontend::read_retained_image(&mut held, &image)
                        })
                    } else {
                        session
                            .take_frame()
                            .map(|frame| frame.rgba)
                            .filter(|pixels| !pixels.is_empty())
                    };
                    fields.push((field, session.machine().observe_cpu().time, picture));
                    if index == 3 {
                        kept = session.encoded_snapshot_parts();
                    }
                    if index == 6 {
                        let snapshot = session.snapshot().unwrap();
                        session.run_field(ControllerState::default());
                        // Restored over drawing that is still in progress.
                        session.restore(&snapshot).unwrap();
                    }
                    if let Some(frontend) = frontend.filter(|_| index == 7) {
                        // The context goes away while a field is drawn.
                        assert!(session.detach_renderer());
                        assert_eq!(session.reattach_renderer(frontend.device()), Ok(true));
                    }
                }
                let least = match (frontend.is_some(), touches) {
                    (false, _) | (_, Touches::Texels) => 0,
                    (true, Touches::Copy) => 1,
                    (true, Touches::Nothing) => 4,
                };
                assert!(drawing >= least, "{touches:?}, {drawing} fields sent");
                session.finish_drawing();
                (fields, kept.unwrap(), session.machine().state_digest())
            };
            let owned = run(None);
            assert!(owned.0.iter().filter(|field| field.2.is_some()).count() >= 4);
            let frontend = TestFrontend::new().unwrap();
            assert!(run(Some(&frontend)) == owned, "{touches:?}");
        }
    }

    /// The guest goes on once the commands are taken, on any device that may
    /// send them.
    #[test]
    fn a_frontend_device_takes_commands_before_the_guest_changes_what_they_load() {
        use pinch64_core::{CartridgeImage, ExecutionExit, RdpOutput, RunRequest};
        use pinch64_rdp::test_support::TestFrontend;

        let frontend = TestFrontend::new().unwrap();
        let mut renderer = Renderer::on_device(frontend.device(), false).unwrap();
        let imported = renderer.rdp.device().rdram_imported;
        let rom = CartridgeImage::from_bytes(multi_submission_rom(Touches::Texels)).unwrap();
        let mut machine = Machine::start_cartridge_ipl3(rom).unwrap();
        assert!(machine.set_rdp_output(RdpOutput::Host));
        machine.set_rdp_deferral(true);
        let mut sent = 0;
        for _ in 0..8 {
            let report = machine.run(RunRequest {
                stop_at: None,
                event_at: None,
                instruction_budget: 20_000_000,
            });
            assert_eq!(report.exit, ExecutionExit::RdpOutputPending);
            let _ = renderer.complete(&mut machine, None).unwrap();
            if machine.rdp_output_sent() {
                sent += 1;
                // A mirror of RDRAM is read back with the submission.
                assert!(!imported || TestFrontend::drawing_unwaited(&renderer.rdp));
            }
        }
        assert!(sent >= 2, "{sent} drawings sent");
    }

    #[test]
    fn an_abandoned_frontend_renderer_leaves_its_drawing_unfinished() {
        use crate::{CartridgeField, CartridgeSession, Halt};
        use pinch64_core::ControllerState;
        use pinch64_rdp::test_support::TestFrontend;

        let frontend = TestFrontend::new().unwrap();
        let mut session =
            CartridgeSession::boot(multi_submission_rom(Touches::Nothing), None).unwrap();
        let mut renderer = Renderer::on_device(frontend.device(), false).unwrap();
        renderer.defer = true;
        assert!(session.attach_renderer(renderer));
        run_until_sent(&mut session);
        session.abandon_frontend_renderer();
        // Nothing can publish it any more, and nothing may try.
        session.finish_drawing();
        assert!(session.snapshot().is_none());
        assert!(matches!(
            session.run_field(ControllerState::default()),
            CartridgeField::Halted(Halt::Render(RenderError::Detached))
        ));
        // A reset on another device starts again.
        session.reset();
        assert_eq!(session.reattach_renderer(RdpDevice::Own), Ok(true));
        assert_eq!(
            session.run_field(ControllerState::default()),
            CartridgeField::Field
        );
        // Abandoned resources keep the device in use.
        std::mem::forget(frontend);
    }

    #[test]
    fn a_failed_restore_keeps_a_drawing_in_progress() {
        use crate::{CartridgeSession, RestoreError};
        use pinch64_core::ControllerState;

        let run = |pending: bool| {
            let mut session =
                CartridgeSession::boot(multi_submission_rom(Touches::Nothing), None).unwrap();
            session.set_pending_pictures(pending);
            let mut renderer = Renderer::new().unwrap();
            renderer.defer = true;
            assert!(session.attach_renderer(renderer));
            for _ in 0..3 {
                session.run_field(ControllerState::default());
            }
            let snapshot = session.snapshot().unwrap();
            session.run_field(ControllerState::default());
            assert_eq!(session.machine().rdp_output_sent(), pending);
            let mut attempts = 0;
            let failed =
                session.prepare_restore_with(&snapshot, None, |retired, bytes, state, at| {
                    attempts += 1;
                    if attempts == 1 {
                        return Err(RenderError::Detached);
                    }
                    let (device, scale) = (&RdpDevice::Own, RenderScale::Native);
                    Renderer::rebuild_after(retired, device, bytes, scale, state, at)
                });
            assert!(matches!(failed, Err(RestoreError::Renderer { .. })));
            let digest = session.machine().state_digest();
            session.run_field(ControllerState::default());
            session.finish_drawing();
            (digest, session.machine().state_digest())
        };
        assert_eq!(run(true), run(false));
    }

    #[test]
    fn a_field_that_fails_on_its_thread_halts_the_session() {
        use crate::{CartridgeField, CartridgeSession, Halt};
        use pinch64_core::ControllerState;

        let mut session =
            CartridgeSession::boot(multi_submission_rom(Touches::Nothing), None).unwrap();
        session.set_pending_pictures(true);
        let mut renderer = Renderer::new().unwrap();
        renderer.defer = true;
        renderer.refuse_field = true;
        assert!(session.attach_renderer(renderer));
        run_until_sent(&mut session);
        assert!(session.take_pending_frame().unwrap().finish().is_err());
        assert!(matches!(
            session.run_field(ControllerState::default()),
            CartridgeField::Halted(Halt::Render(RenderError::Renderer(
                RdpError::InvalidArgument
            )))
        ));
        assert!(session.snapshot().is_none());
        // The next renderer starts over.
        session.reset();
        for _ in 0..4 {
            assert_eq!(
                session.run_field(ControllerState::default()),
                CartridgeField::Field
            );
        }
        session.finish_drawing();
        assert!(session.snapshot().is_some());
    }

    /// When the guest changes what deferred commands load, they go to the
    /// renderer's thread before the field starts.
    #[test]
    fn commands_go_to_the_thread_when_the_guest_changes_what_they_load() {
        use crate::{CartridgeField, CartridgeSession, Halt};

        for touches in [Touches::Nothing, Touches::Texels] {
            let mut session = CartridgeSession::boot(multi_submission_rom(touches), None).unwrap();
            session.set_pending_pictures(true);
            let mut renderer = Renderer::new().unwrap();
            renderer.defer = true;
            // Only the thread fails, which the next use of the renderer reports.
            renderer.refuse_field = true;
            assert!(session.attach_renderer(renderer));
            let mut last = CartridgeField::Field;
            for _ in 0..8 {
                last = session.run_field(pinch64_core::ControllerState::default());
                if last != CartridgeField::Field || session.machine().rdp_output_sent() {
                    break;
                }
            }
            let failed = matches!(
                last,
                CartridgeField::Halted(Halt::Render(RenderError::Renderer(
                    RdpError::InvalidArgument
                )))
            );
            assert_eq!(failed, touches == Touches::Texels, "{last:?}");
        }
    }

    /// A caller that asks between fields would otherwise wait for the drawing.
    #[test]
    fn only_enabled_draw_counts_wait_for_a_sent_field() {
        for count in [false, true] {
            let rom = multi_submission_rom(Touches::Nothing);
            let mut session = crate::CartridgeSession::boot(rom, None).unwrap();
            session.set_pending_pictures(true);
            let mut renderer = Renderer::new().unwrap();
            renderer.defer = true;
            if count {
                renderer.enable_draw_counts();
            }
            assert!(session.attach_renderer(renderer));
            run_until_sent(&mut session);
            let draws = session.take_rdp_draws();
            let sent = session.renderer().unwrap().sent.as_ref().unwrap();
            assert_eq!(matches!(sent, Sent::Thread(_)), !count);
            assert_eq!(draws.is_some_and(|draws| !draws.targets.is_empty()), count);
        }
    }

    #[test]
    fn deferred_publication_renders_the_same_fields_with_fewer_publications() {
        use crate::{CartridgeField, CartridgeSession};
        use pinch64_core::ControllerState;

        let rom = multi_submission_rom(Touches::Copy);
        let run = |defer, run_field: &mut dyn FnMut(&mut CartridgeSession) -> CartridgeField| {
            let mut session = CartridgeSession::boot(rom.clone(), None).unwrap();
            let mut renderer = Renderer::new().unwrap();
            renderer.defer = defer;
            renderer.enable_draw_counts();
            assert!(session.attach_renderer(renderer));
            let mut fields = Vec::new();
            for _ in 0..8 {
                let field = run_field(&mut session);
                let frame = session.take_frame();
                fields.push((field, session.machine().observe_cpu().time, frame));
            }
            let digest = session.machine().state_digest();
            let draws = session.take_rdp_draws().unwrap();
            (fields, digest, draws)
        };
        let mut ordinary =
            |session: &mut CartridgeSession| session.run_field(ControllerState::default());
        let (immediate, immediate_digest, immediate_draws) = run(false, &mut ordinary);
        let (deferred, deferred_digest, deferred_draws) = run(true, &mut ordinary);
        let presented: Vec<_> = immediate
            .iter()
            .filter_map(|(field, _, frame)| (*field == CartridgeField::Field).then_some(frame))
            .collect();
        assert!(presented.len() >= 4, "the guest presents fields");
        assert!(
            presented.windows(2).any(|pair| pair[0] != pair[1]),
            "the image changes between fields"
        );
        // Immediate publication is the oracle: deferral is a host choice
        // that must not change anything the guest or the player observes.
        assert_eq!(deferred.len(), immediate.len());
        for (index, (deferred, immediate)) in deferred.iter().zip(&immediate).enumerate() {
            assert_eq!(deferred.0, immediate.0, "field {index}");
            assert_eq!(deferred.1, immediate.1, "field {index}");
            assert!(deferred.2 == immediate.2, "field {index} frame differs");
        }
        assert_eq!(deferred_digest, immediate_digest);
        assert!(
            // Only the CPU read publishes in each iteration. The fills, the
            // Z-tested draw and the texture feedback share its publication.
            // A field presentation can split one iteration's batch.
            3 * deferred_draws.publications <= immediate_draws.publications + 3 * 8,
            "{} deferred vs {} immediate publications",
            deferred_draws.publications,
            immediate_draws.publications
        );
    }

    #[test]
    fn publication_combines_changes_only_across_matching_storage() {
        // Two distant pixels with a long unchanged tail. Offset the
        // target so addresses and offsets into the readback differ.
        let before = [0x42; 320];
        let mut after = before;
        after[3..5].copy_from_slice(&[0x20, 0x80]);
        after[135] = 0x90;
        let publish = |raw: Option<&[u8]>, filtered| {
            let mut writes = Vec::new();
            let change = changed_span(&before, &after);
            append_data_writes(&mut writes, 0x2000, &before, &after, change, raw, filtered)?;
            Ok::<_, RenderError>(writes)
        };
        let joined = [RdpWrite {
            address: 0x2003,
            bytes: &after[3..136],
        }];
        assert_eq!(publish(Some(&before), false).unwrap(), joined);
        let mut stored = before;
        stored[2] = 0x70;
        stored[136] = 0x11;
        assert_eq!(publish(Some(&stored), false).unwrap(), joined);

        // A newer byte in the gap must survive. When the same byte
        // represents an ambiguous filtered read, publishing must fail.
        stored = before;
        stored[64] = 0xaa;
        let exact = [
            RdpWrite {
                address: 0x2003,
                bytes: &[0x20, 0x80],
            },
            RdpWrite {
                address: 0x2087,
                bytes: &[0x90],
            },
        ];
        assert_eq!(publish(Some(&stored), false).unwrap(), exact);
        assert_eq!(publish(None, false).unwrap(), exact);
        assert_eq!(
            publish(Some(&stored), true),
            Err(RenderError::AmbiguousRdramWrite)
        );
        assert_eq!(publish(None, true), Err(RenderError::UnmappedRdram));

        // Every byte that differs from storage also changed in the draw.
        // It is safe to return those writes under filtering.
        stored[64] = before[64];
        stored[3] = 0xff;
        assert_eq!(publish(Some(&stored), true).unwrap(), exact);
    }

    #[test]
    fn changed_runs_cross_block_boundaries() {
        let before = vec![0u8; 300];
        let mut after = before.clone();
        for index in [0, 63, 64, 65, 200, 299] {
            after[index] = 1;
        }
        let runs: Vec<_> = changed_runs(&before, &after).collect();
        assert_eq!(runs, [0..1, 63..66, 200..201, 299..300]);
        assert_eq!(changed_span(&before, &after), Some(0..300));
        assert_eq!(changed_span(&before, &before), None);
        assert_eq!(changed_runs(&before, &before).count(), 0);
        after.fill(0);
        after[130] = 7;
        assert_eq!(changed_span(&before, &after), Some(130..131));
    }
}

#[cfg(test)]
mod draw_window_tests {
    use pinch64_core::RdpDrawRegisters;

    use super::draw_avoids_dirty_pages;

    #[test]
    fn image_planes_can_abut_at_the_exclusive_scissor_row() {
        // RGBA16 and Z16, 320 pixels wide and 240 rows, occupy 0x25800 bytes
        // each. Both bases and the end of the second plane are known here.
        let registers = RdpDrawRegisters {
            color_image: Some([0x3f10_013f, 0x20000]),
            depth_image: Some([0x3e00_0000, 0x45800]),
            scissor: Some([0x2d00_0000, 240 * 4]),
        };
        let rdram = 4 * 1024 * 1024;
        let outside = 0x6b000..0x6c000;
        assert!(draw_avoids_dirty_pages(registers, &outside, rdram, false));
        for dirty in [0x20000..0x21000, 0x6a000..0x6b000] {
            assert!(!draw_avoids_dirty_pages(registers, &dirty, rdram, false));
        }
        let partial_next_row = RdpDrawRegisters {
            scissor: Some([0x2d00_0000, 240 * 4 + 1]),
            ..registers
        };
        assert!(!draw_avoids_dirty_pages(
            partial_next_row,
            &outside,
            rdram,
            false
        ));
    }
}
