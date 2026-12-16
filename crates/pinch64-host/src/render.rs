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
//! mirror of what its RDRAM and hidden RDRAM hold and sends only what differs
//! from the machine, comparing only the pages the machine reports as written
//! since the previous update. After a submission it reads back only the images its commands can
//! write ([`WriteTargets`]), and debug builds check that nothing else changed.
//! Each completion returns TMEM to the machine, which also records the register
//! state. After a restore the renderer is rebuilt from that record
//! ([`Renderer::restore`]).

use std::ops::Range;

use pinch64_core::{
    Machine, RDP_TMEM_BYTES, RdpCapture, RdpCompletion, RdpCompletionError, RdpDrawProgress,
    RdpDrawRegisters, RdpHiddenWrite, RdpWrite,
};
use pinch64_rdp::{
    CommandError, Continuation, RDRAM_BASE_BYTES, RDRAM_EXPANDED_BYTES, Rdp, RdpError, Scanout,
    ViRegister,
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
    /// What the renderer's RDRAM holds, in guest byte order, while `synced`.
    rdram: Vec<u8>,
    /// What the renderer's hidden RDRAM holds while `synced`: the machine's
    /// two-bit values.
    hidden: Vec<u8>,
    /// The machine's RDRAM at the latest sync, then the readback.
    scratch: Vec<u8>,
    /// The machine's hidden RDRAM at the latest sync, then the raw readback,
    /// then the masked readback once the machine has it.
    hidden_scratch: Vec<u8>,
    /// The readback with only the two ninth bits of each halfword.
    hidden_masked: Vec<u8>,
    /// Whether `rdram` and `hidden` match the renderer, `scratch` and
    /// `hidden_scratch` match them, and the machine matches them outside the
    /// pages it has not yet reported as written. The incremental sync relies
    /// on all three. Cleared by a reset and while an exchange that can fail
    /// midway is in progress.
    synced: bool,
    targets: WriteTargets,
    frame: Option<Scanout>,
    join_after_load: bool,
    normalize_load_depth: bool,
    load_draw_counts: Option<LoadDrawCounts>,
}

#[derive(Default)]
struct LoadDrawCounts {
    loads: u64,
    attempted: u64,
    joined: u64,
    refused_dirty: u64,
    missing_registers: u64,
    unsupported_binding: u64,
    depth_outside_rdram: u64,
    depth_wrap_disjoint: u64,
    shared_pages: u64,
    normalized_depth_checks: u64,
    normalized_depth_joins: u64,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if let Some(counts) = &self.load_draw_counts {
            eprintln!(
                "Pinch64 load-draw probe: loads={} attempted={} joined={} refused_dirty={} missing_registers={} unsupported_binding={} depth_outside_rdram={} depth_wrap_disjoint={} shared_pages={} normalized_depth_checks={} normalized_depth_joins={}",
                counts.loads,
                counts.attempted,
                counts.joined,
                counts.refused_dirty,
                counts.missing_registers,
                counts.unsupported_binding,
                counts.depth_outside_rdram,
                counts.depth_wrap_disjoint,
                counts.shared_pages,
                counts.normalized_depth_checks,
                counts.normalized_depth_joins
            );
        }
    }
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
            rdram: vec![0; bytes],
            hidden: vec![0; bytes / 2],
            scratch: vec![0; bytes],
            hidden_scratch: vec![0; bytes / 2],
            hidden_masked: vec![0; bytes / 2],
            synced: false,
            targets: WriteTargets::default(),
            frame: None,
            join_after_load: std::env::var("PINCH64_RDP_LOAD_DRAW_PROBE").as_deref() == Ok("1"),
            normalize_load_depth: std::env::var("PINCH64_RDP_NORMALIZE_LOAD_DEPTH").as_deref()
                == Ok("1"),
            load_draw_counts: (std::env::var("PINCH64_RDP_LOAD_DRAW_COUNTS").as_deref() == Ok("1"))
                .then(LoadDrawCounts::default),
        })
    }

    pub(crate) fn rdram_bytes(&self) -> usize {
        self.rdram.len()
    }

    /// Replace the RDP state with a fresh instance and forget the frame, for a
    /// cold boot of the machine it serves.
    pub(crate) fn reset(&mut self) -> Result<(), RenderError> {
        self.frame = None;
        self.synced = false;
        self.targets = WriteTargets::default();
        self.rdp = Rdp::new(self.rdram_bytes()).map_err(RenderError::Renderer)?;
        Ok(())
    }

    /// Replace the RDP state with one rebuilt from the machine's record, for a
    /// restore of the machine it serves, and forget the frame.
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
    pub(crate) fn restore(
        &mut self,
        machine: &Machine,
        continuation: Continuation,
    ) -> Result<(), RenderError> {
        let state = machine
            .rdp_state()
            .expect("session snapshots are never taken while a submission is pending");
        self.reset()?;
        let mut upload = Vec::new();
        if state.tmem.iter().any(|&byte| byte != 0) {
            self.rdp
                .rdram()
                .map_err(RenderError::Renderer)?
                .write(0, &state.tmem[..])
                .expect("TMEM fits in RDRAM");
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
            self.targets.observe(command);
            self.rdp.command(command).map_err(RenderError::Command)?;
        }
        self.rdp
            .set_continuation(continuation)
            .map_err(RenderError::Renderer)?;
        #[cfg(debug_assertions)]
        assert!(
            self.rdp.tmem().map_err(RenderError::Renderer)?[..] == state.tmem[..],
            "the rebuilt renderer does not hold the machine's TMEM"
        );
        Ok(())
    }

    pub fn rdp(&self) -> &Rdp {
        &self.rdp
    }

    pub(crate) fn frame(&self) -> Option<&Scanout> {
        self.frame.as_ref()
    }

    /// Make the renderer's RDRAM and hidden RDRAM equal to the machine's,
    /// sending only what changed since the renderer last matched it.
    ///
    /// The machine reports which pages anything other than this renderer's
    /// completions may have written ([`Machine::take_rdram_writes_for_rdp`]),
    /// and only those are compared. Outside them, `scratch` and
    /// `hidden_scratch` already equal the mirrors.
    fn sync(&mut self, machine: &mut Machine) -> Result<(), RenderError> {
        let written = machine.take_rdram_writes_for_rdp();
        let full = 0..self.rdram.len() as u32;
        let ranges = match written {
            Some(ranges) if self.synced => ranges,
            _ => vec![full.clone()],
        };
        for range in &ranges {
            let bytes = range.start as usize..range.end as usize;
            let values = hidden_range(&bytes);
            if !machine.read_rdram_for_rdp(range.start, &mut self.scratch[bytes])
                || !machine.read_hidden_rdram_for_rdp(range.start, &mut self.hidden_scratch[values])
            {
                // Nothing was sent, but the scratch buffers may have changed.
                self.synced = false;
                return Err(RenderError::UnmappedRdram);
            }
        }
        if !std::mem::take(&mut self.synced) {
            // The renderer's contents are unknown: send everything.
            self.rdp
                .rdram()
                .map_err(RenderError::Renderer)?
                .write(0, &self.scratch)
                .expect("renderer RDRAM has the machine's size");
            self.rdram.copy_from_slice(&self.scratch);
            self.rdp
                .set_hidden_rdram(&self.hidden_scratch)
                .map_err(RenderError::Renderer)?;
            self.hidden.copy_from_slice(&self.hidden_scratch);
            self.synced = true;
            #[cfg(debug_assertions)]
            self.check_synced(machine)?;
            return Ok(());
        }
        let mut runs = Vec::new();
        for range in &ranges {
            let bytes = range.start as usize..range.end as usize;
            let start = bytes.start;
            runs.extend(
                changed_runs(&self.rdram[bytes.clone()], &self.scratch[bytes.clone()])
                    .map(|run| start + run.start..start + run.end),
            );
        }
        if !runs.is_empty() {
            let mut access = self.rdp.rdram().map_err(RenderError::Renderer)?;
            for run in runs {
                access
                    .write(run.start, &self.scratch[run.clone()])
                    .expect("renderer RDRAM has the machine's size");
                self.rdram[run.clone()].copy_from_slice(&self.scratch[run]);
            }
        }
        // Dirty ranges can be far apart. Write the changed span within each
        // range so the gaps between them do not reach the renderer.
        for range in &ranges {
            let values = hidden_range(&(range.start as usize..range.end as usize));
            if let Some(span) = changed_span(
                &self.hidden[values.clone()],
                &self.hidden_scratch[values.clone()],
            ) {
                let span = values.start + span.start..values.start + span.end;
                self.rdp
                    .write_hidden_rdram(span.start, &self.hidden_scratch[span.clone()])
                    .map_err(RenderError::Renderer)?;
                self.hidden[span.clone()].copy_from_slice(&self.hidden_scratch[span]);
            }
        }
        self.synced = true;
        #[cfg(debug_assertions)]
        self.check_synced(machine)?;
        Ok(())
    }

    /// Debug builds confirm that a sync leaves the renderer and its mirrors
    /// holding exactly the machine's RDRAM and hidden RDRAM, read afresh.
    #[cfg(debug_assertions)]
    fn check_synced(&mut self, machine: &Machine) -> Result<(), RenderError> {
        let mut expected = vec![0; self.rdram.len()];
        let mut expected_hidden = vec![0; self.hidden.len()];
        assert!(machine.read_rdram_for_rdp(0, &mut expected));
        assert!(machine.read_hidden_rdram_for_rdp(0, &mut expected_hidden));
        let mut rdram = vec![0; self.rdram.len()];
        self.rdp
            .rdram()
            .map_err(RenderError::Renderer)?
            .read(0, &mut rdram)
            .expect("renderer RDRAM has the machine's size");
        let hidden = self.rdp.hidden_rdram().map_err(RenderError::Renderer)?;
        assert!(
            rdram == expected && hidden == expected_hidden,
            "the renderer does not hold the machine's RDRAM after a sync"
        );
        assert!(
            self.rdram == expected && self.hidden == expected_hidden,
            "the mirrors do not hold the machine's RDRAM after a sync"
        );
        assert!(
            self.scratch == expected && self.hidden_scratch == expected_hidden,
            "the scratch buffers do not hold the machine's RDRAM after a sync"
        );
        Ok(())
    }

    /// Publish the pending submission and a following draw if it can share
    /// the same readback while preserving the machine's memory dependencies.
    pub(crate) fn complete(
        &mut self,
        machine: &mut Machine,
        draw_budget: Option<u64>,
    ) -> Result<RdpDrawProgress, RenderError> {
        let capture = Self::take_capture(machine)?;
        let load =
            (self.join_after_load || self.load_draw_counts.is_some()) && capture.loads_only();
        let join_after_load = self.join_after_load && load;
        let normalize_load_depth = join_after_load && self.normalize_load_depth;
        let budget = draw_budget.filter(|&budget| {
            budget > 1
                && (join_after_load || capture.draws_only())
                && machine.can_extend_pending_draw()
        });
        self.sync(machine)?;
        let mut targets = self.enqueue_capture(&capture)?;
        let mut progress = RdpDrawProgress::default();
        let mut dirty_refusal = None;
        let mut normalized_depth = false;
        let admitted = budget.filter(|_| join_after_load || !targets.is_empty());
        if let Some(budget) = admitted {
            // Keep the backend pass boundary, but share the final host wait.
            // The first pass reads from the mirror synchronized above. The
            // machine can write separate backing pages while the mirror stays
            // untouched, including the source of an already-queued load.
            debug_assert!(!join_after_load || targets.is_empty());
            self.rdp.flush_commands().map_err(RenderError::Renderer)?;
            let rdram = self.rdram.len();
            progress = machine.advance_pending_draw(budget, &targets, |registers, dirty| {
                normalized_depth = normalize_load_depth
                    && registers
                        .depth_image
                        .is_some_and(|[_, address]| (address & 0xff_ffff) as usize >= rdram);
                dirty_refusal = draw_dirty_page_refusal(registers, dirty, rdram, normalized_depth);
                dirty_refusal.is_none()
            });
            if progress.joined {
                let next = Self::take_capture(machine)?;
                self.targets.pending.extend(targets);
                targets = self.enqueue_capture(&next)?;
            }
        }
        // Unrelated DMA pages stay recorded for the next ordinary sync.
        self.publish(machine, targets)?;
        if load && let Some(counts) = &mut self.load_draw_counts {
            counts.loads += 1;
            counts.attempted += u64::from(admitted.is_some());
            counts.joined += u64::from(progress.joined);
            counts.refused_dirty += u64::from(dirty_refusal.is_some());
            counts.normalized_depth_checks += u64::from(normalized_depth);
            counts.normalized_depth_joins += u64::from(normalized_depth && progress.joined);
            match dirty_refusal {
                Some(DirtyDrawRefusal::MissingRegisters) => counts.missing_registers += 1,
                Some(DirtyDrawRefusal::UnsupportedBinding) => counts.unsupported_binding += 1,
                Some(DirtyDrawRefusal::DepthOutsideRdram { wrap_disjoint }) => {
                    counts.depth_outside_rdram += 1;
                    counts.depth_wrap_disjoint += u64::from(wrap_disjoint);
                }
                Some(DirtyDrawRefusal::SharedPages) => counts.shared_pages += 1,
                None => {}
            }
        }
        Ok(progress)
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

    fn enqueue_capture(&mut self, capture: &RdpCapture) -> Result<Vec<Range<usize>>, RenderError> {
        // From here until the mirrors take the readback, they may not match.
        self.synced = false;
        for command in &capture.commands {
            self.targets.observe(command);
            self.rdp.command(command).map_err(RenderError::Command)?;
        }
        Ok(self.targets.take(self.rdram.len()))
    }

    fn publish(
        &mut self,
        machine: &mut Machine,
        targets: Vec<Range<usize>>,
    ) -> Result<(), RenderError> {
        {
            let access = self.rdp.rdram().map_err(RenderError::Renderer)?;
            for range in &targets {
                access
                    .read(range.start, &mut self.scratch[range.clone()])
                    .expect("targets lie within RDRAM");
            }
        }
        for range in &targets {
            let values = hidden_range(range);
            self.rdp
                .read_hidden_rdram(values.start, &mut self.hidden_scratch[values.clone()])
                .map_err(RenderError::Renderer)?;
            // A halfword has two ninth bits, so only those are returned, and
            // any wider value is replaced in the renderer below. This is a
            // safeguard: paraLLEl-RDP's I4 store writes back the alpha it
            // loaded from hidden RDRAM, or 0 in COPY mode, so no wider value
            // is expected.
            for (masked, &raw) in self.hidden_masked[values.clone()]
                .iter_mut()
                .zip(&self.hidden_scratch[values])
            {
                *masked = raw & 0b11;
            }
        }
        #[cfg(debug_assertions)]
        self.check_targets(&targets)?;
        let mut writes = Vec::new();
        let mut hidden_writes = Vec::new();
        for range in &targets {
            let start = range.start;
            writes.extend(
                changed_runs(&self.rdram[range.clone()], &self.scratch[range.clone()]).map(|run| {
                    RdpWrite {
                        address: (start + run.start) as u32,
                        bytes: &self.scratch[start + run.start..start + run.end],
                    }
                }),
            );
            let values = hidden_range(range);
            let first = values.start;
            hidden_writes.extend(
                changed_runs(&self.hidden[values.clone()], &self.hidden_masked[values]).map(
                    |run| RdpHiddenWrite {
                        address: 2 * (first + run.start) as u32,
                        values: &self.hidden_masked[first + run.start..first + run.end],
                    },
                ),
            );
        }
        for range in &targets {
            let values = hidden_range(range);
            let masked = &self.hidden_masked[values.clone()];
            if self.hidden_scratch[values.clone()] != *masked {
                // Completions are not reported as written, so the next sync
                // would not replace a wider value: replace it now, before the
                // machine completes, so a failure leaves the submission pending.
                self.rdp
                    .write_hidden_rdram(values.start, masked)
                    .map_err(RenderError::Renderer)?;
            }
        }
        // Only loads change TMEM and each reads RDRAM, so every change ends a
        // submission here: returning it keeps the machine's record current.
        let tmem: Box<[u8; RDP_TMEM_BYTES]> = self
            .rdp
            .tmem()
            .map_err(RenderError::Renderer)?
            .into_boxed_slice()
            .try_into()
            .expect("TMEM has its fixed size");
        machine
            .finish_rdp_submission(RdpCompletion {
                writes: &writes,
                hidden: &hidden_writes,
                tmem: Some(&tmem),
            })
            .map_err(RenderError::Completion)?;
        for range in &targets {
            self.rdram[range.clone()].copy_from_slice(&self.scratch[range.clone()]);
            let values = hidden_range(range);
            self.hidden[values.clone()].copy_from_slice(&self.hidden_masked[values.clone()]);
            self.hidden_scratch[values.clone()].copy_from_slice(&self.hidden_masked[values]);
        }
        self.synced = true;
        Ok(())
    }

    /// Debug builds confirm that the renderer changed nothing outside the
    /// submission's write targets, which the readback alone relies on.
    #[cfg(debug_assertions)]
    fn check_targets(&mut self, targets: &[Range<usize>]) -> Result<(), RenderError> {
        let mut rdram = vec![0; self.rdram.len()];
        self.rdp
            .rdram()
            .map_err(RenderError::Renderer)?
            .read(0, &mut rdram)
            .expect("renderer RDRAM has the machine's size");
        let mut hidden = self.rdp.hidden_rdram().map_err(RenderError::Renderer)?;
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

    /// Scan out the field that just started.
    pub(crate) fn scan_out(&mut self, machine: &mut Machine) -> Result<(), RenderError> {
        self.sync(machine)?;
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

/// The hidden RDRAM values (one per halfword) that cover the bytes of `range`.
fn hidden_range(range: &Range<usize>) -> Range<usize> {
    range.start / 2..range.end.div_ceil(2)
}

/// The pinned renderer's tile initialization reads both bound planes through
/// the deduced image height, including pixels outside the primitive's write
/// bounds. Upper-bound the height by the scissor and include depth and hidden
/// coverage even when the mode would use fewer inputs.
enum DirtyDrawRefusal {
    MissingRegisters,
    UnsupportedBinding,
    DepthOutsideRdram { wrap_disjoint: bool },
    SharedPages,
}

fn draw_dirty_page_refusal(
    registers: RdpDrawRegisters,
    dirty: &Range<usize>,
    rdram: usize,
    normalize_depth: bool,
) -> Option<DirtyDrawRefusal> {
    let (Some([format, color]), Some([_, depth]), Some([_, scissor])) = (
        registers.color_image,
        registers.depth_image,
        registers.scissor,
    ) else {
        return Some(DirtyDrawRefusal::MissingRegisters);
    };
    let color_bpp = match format >> 19 & 31 {
        2 => 2,
        3 => 4,
        _ => return Some(DirtyDrawRefusal::UnsupportedBinding),
    };
    let pixels = ((format & 1023) as usize + 1) * (((scissor & 0xfff) >> 2) as usize + 1);
    let color = (color & 0xff_ffff) as usize;
    let depth = (depth & 0xff_ffff) as usize;
    // The machine has qualified an identity map. At native scale the
    // pinned renderer masks the depth index for both data and hidden
    // accesses and wraps its mirrored page indices. Require the entire
    // resulting plane within installed RDRAM, with no wrap or alias.
    let depth = if normalize_depth {
        depth & (rdram - 1)
    } else {
        depth
    };
    let disjoint = |a: &Range<usize>, b: &Range<usize>| a.end <= b.start || b.end <= a.start;
    let color_plane = color..color + pixels * color_bpp;
    let depth_plane = depth..depth + pixels * 2;
    if !color.is_multiple_of(8)
        || !depth.is_multiple_of(8)
        || color_plane.end > rdram
        || !disjoint(&color_plane, &depth_plane)
    {
        return Some(DirtyDrawRefusal::UnsupportedBinding);
    }
    if depth_plane.end > rdram {
        // Attribution only. The current guard still refuses this binding.
        let start = depth % rdram;
        let wrapped = start..start + depth_plane.len();
        return Some(DirtyDrawRefusal::DepthOutsideRdram {
            wrap_disjoint: wrapped.end <= rdram
                && disjoint(&color_plane, &wrapped)
                && disjoint(&color_plane, dirty)
                && disjoint(&wrapped, dirty),
        });
    }
    if !disjoint(&color_plane, dirty) || !disjoint(&depth_plane, dirty) {
        return Some(DirtyDrawRefusal::SharedPages);
    }
    None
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
/// commands start a render pass.
#[derive(Default)]
struct WriteTargets {
    /// Color image address, width in pixels and bytes per pixel.
    color: Option<(usize, usize, usize)>,
    /// Depth image address. Upstream starts it at 0.
    depth: usize,
    /// The scissor's lower bound, in quarter lines. Upstream starts it at 0.
    scissor_ylo: usize,
    scissor_yhi: usize,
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
            }
            0x3e => self.depth = (words[1] & 0xff_fffe) as usize,
            0x2d => {
                self.scissor_ylo = (words[0] & 0xfff) as usize;
                self.scissor_yhi = (words[1] & 0xfff) as usize;
            }
            // Triangles, texture rectangles and fill rectangles.
            0x08..=0x0f | 0x24 | 0x25 | 0x36 => {
                if let Some((address, width, bytes_per_pixel)) = self.color {
                    let (first_row, end_row) = if matches!(opcode, 0x08..=0x0f) {
                        // YH and YL are signed 14-bit quarter-scanline bounds.
                        // The renderer clips both before computing active spans.
                        let yh = ((words[1] << 18) as i32) >> 18;
                        let yl = ((words[0] << 18) as i32) >> 18;
                        (
                            (yh.max(0) as usize).max(self.scissor_ylo) / 4,
                            (yl.max(0) as usize).min(self.scissor_yhi).div_ceil(4),
                        )
                    } else {
                        // Keep the conservative scissor span for rectangles.
                        (0, (self.scissor_yhi >> 2) + 1)
                    };
                    if first_row < end_row {
                        let first = width * first_row;
                        let end = width * end_row;
                        self.pending.push(
                            address + first * bytes_per_pixel..address + end * bytes_per_pixel,
                        );
                        self.pending
                            .push(self.depth + first * 2..self.depth + end * 2);
                    }
                }
            }
            _ => {}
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

/// The smallest range holding every difference between `before` and `after`.
fn changed_span(before: &[u8], after: &[u8]) -> Option<Range<usize>> {
    let start = first_difference(before, after)?;
    let end = after.len()
        - before
            .iter()
            .rev()
            .zip(after.iter().rev())
            .position(|(a, b)| a != b)
            .expect("a difference exists");
    Some(start..end)
}

/// The index of the first difference, comparing whole blocks first.
fn first_difference(before: &[u8], after: &[u8]) -> Option<usize> {
    const BLOCK: usize = 64;
    let mut index = 0;
    for (a, b) in before.chunks(BLOCK).zip(after.chunks(BLOCK)) {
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
    const FILL: [u32; 2] = [0x3600_0000, 0];
    const SYNC_FULL: [u32; 2] = [0x2900_0000, 0];

    #[test]
    fn only_drawing_commands_have_targets() {
        assert_eq!(targets(&[&COLOR_16, &SCISSOR_240, &DEPTH, &SYNC_FULL]), []);
    }

    #[test]
    fn a_draw_targets_the_color_and_depth_images_down_to_the_scissor() {
        // 241 lines: one past the scissor's last partial line.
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
