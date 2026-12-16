// SPDX-License-Identifier: GPL-3.0-or-later

//! Disposable observation-only attribution for the first native boundary guard.

use std::{env, ops::Range};

use super::{
    DecodedLoop, LoopView, MAX_INSTRUCTIONS, RegionData, decode_loop_with_side_detail, leaf,
};
use crate::{
    Machine, RunRequest, SoftwareException, VirtualAddress,
    integer_ir::{Action, DataWidth, IntegerOp},
};

const BOUNDARIES: [&str; 9] = [
    "budget",
    "request",
    "timer",
    "device",
    "legacy_device",
    "stop_pc",
    "rsp_running",
    "rsp_retry",
    "sp_dma",
];
pub(super) const RSP_RUNNING: usize = 6;
#[cfg(test)]
pub(super) const REQUEST_EVENT: usize = 1;
#[cfg(test)]
pub(super) const SP_DMA: usize = 8;

#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum Shadow {
    Length,
    InstructionView,
    LeafBoundary,
    LeafFraming,
    UnsupportedShape,
    RegisterOnly,
    RegisterSideExit,
    DataLineReady,
    DataLineGuard,
    ReadOnlyReady,
    ReadOnlyGuard,
}

const SHADOW_NAMES: [&str; 11] = [
    "length",
    "instruction_view",
    "leaf_boundary",
    "leaf_framing",
    "unsupported_shape",
    "register_only",
    "register_side_exit",
    "data_line_ready",
    "data_line_guard",
    "read_only_ready",
    "read_only_guard",
];

// The decoder reports its first failed gate. Instances are attempt counts.
#[derive(Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum DecodeRefusal {
    TerminalDirectJump,
    TerminalRegisterJump,
    TerminalBranchLikely,
    TerminalBranchLikelyLink,
    TerminalBranchLink,
    TerminalTarget,
    TerminalOther,
    TerminalLikelySlot,
    IrSpecial,
    IrCoprocessor,
    IrMemory,
    IrOther,
    SideLikely,
    SideLikelyLink,
    SideLink,
    SideTargetInRegion,
    SideTargetBeforeRegion,
    SideMultipleForwardExits,
    SideInvalidSlot,
    SideOtherControl,
    MemoryByteLoad,
    MemoryByteUnsignedLoad,
    MemoryHalfwordLoad,
    MemoryHalfwordUnsignedLoad,
    MemoryWordLoad,
    MemoryDoublewordLoad,
    MemoryStore,
    MemoryLinked,
    MemoryMerge,
    MemoryCoprocessor,
    MemoryMultipleBases,
    MemoryDisplacement,
    MemorySideExit,
    MemoryBaseWritten,
    MemorySpan,
    CheckedArithmetic,
    HiLo,
    CoprocessorOperation,
    OtherOperation,
    OtherSync,
    OtherCacheIndexInvalidateI,
    OtherCacheIndexWritebackInvalidateD,
    OtherCacheIndexLoadTag,
    OtherCacheIndexStoreTag,
    OtherCacheCreateDirtyD,
    OtherCacheHitInvalidateI,
    OtherCacheHitInvalidateD,
    OtherCacheFillI,
    OtherCacheHitWritebackInvalidateD,
    OtherCacheHitWritebackI,
    OtherCacheHitWritebackD,
    OtherCacheUnknown,
    OtherSyscall,
    OtherBreakpoint,
    OtherSoftwareTrap,
    OtherConditionalTrap,
    OtherExceptionReturn,
    NoArithmetic,
    LeafShape,
}

const SHAPE_REASONS: [&str; DecodeRefusal::LeafShape as usize + 1] = [
    "terminal_direct_jump",
    "terminal_register_jump",
    "terminal_branch_likely",
    "terminal_branch_likely_link",
    "terminal_branch_link",
    "terminal_target",
    "terminal_other",
    "terminal_likely_slot",
    "ir_special",
    "ir_coprocessor",
    "ir_memory",
    "ir_other",
    "side_likely",
    "side_likely_link",
    "side_link",
    "side_target_in_region",
    "side_target_before_region",
    "side_multiple_forward_exits",
    "side_invalid_slot",
    "side_other_control",
    "memory_byte_load",
    "memory_byte_unsigned_load",
    "memory_halfword_load",
    "memory_halfword_unsigned_load",
    "memory_word_load",
    "memory_doubleword_load",
    "memory_store",
    "memory_linked",
    "memory_merge",
    "memory_coprocessor",
    "memory_multiple_bases",
    "memory_displacement",
    "memory_side_exit",
    "memory_base_written",
    "memory_span",
    "checked_arithmetic",
    "hi_lo",
    "coprocessor_operation",
    "other_operation_unclassified",
    "other_sync",
    "other_cache_index_invalidate_i",
    "other_cache_index_writeback_invalidate_d",
    "other_cache_index_load_tag",
    "other_cache_index_store_tag",
    "other_cache_create_dirty_d",
    "other_cache_hit_invalidate_i",
    "other_cache_hit_invalidate_d",
    "other_cache_fill_i",
    "other_cache_hit_writeback_invalidate_d",
    "other_cache_hit_writeback_i",
    "other_cache_hit_writeback_d",
    "other_cache_unknown",
    "other_syscall",
    "other_breakpoint",
    "other_software_trap",
    "other_conditional_trap",
    "other_exception_return",
    "no_arithmetic",
    "leaf_shape",
];

fn shape_reason_counts(
    counts: [u64; SHAPE_REASONS.len()],
) -> impl Iterator<Item = (&'static str, u64)> {
    let other = counts
        [DecodeRefusal::OtherOperation as usize..=DecodeRefusal::OtherExceptionReturn as usize]
        .iter()
        .sum();
    SHAPE_REASONS
        .into_iter()
        .zip(counts)
        .chain([("other_operation", other)])
}

const LENGTH_BUCKETS: [&str; 5] = [
    "length_25_32",
    "length_33_48",
    "length_49_64",
    "length_65_128",
    "length_over_128",
];

impl DecodeRefusal {
    pub(super) fn unlowered(word: u32) -> Self {
        match word >> 26 {
            0 => Self::IrSpecial,
            0x10..=0x13 => Self::IrCoprocessor,
            0x1a..=0x1b | 0x20..=0x2e | 0x30..=0x3f => Self::IrMemory,
            _ => Self::IrOther,
        }
    }

    pub(super) fn unsupported_action(action: &Action) -> Self {
        match action {
            Action::Load {
                width, unsigned, ..
            } => match (width, unsigned) {
                (DataWidth::Byte, false) => Self::MemoryByteLoad,
                (DataWidth::Byte, true) => Self::MemoryByteUnsignedLoad,
                (DataWidth::Halfword, false) => Self::MemoryHalfwordLoad,
                (DataWidth::Halfword, true) => Self::MemoryHalfwordUnsignedLoad,
                (DataWidth::Word, _) => Self::MemoryWordLoad,
                (DataWidth::Doubleword, _) => Self::MemoryDoublewordLoad,
            },
            Action::Store { .. } => Self::MemoryStore,
            Action::Linked { .. } => Self::MemoryLinked,
            Action::Merge { .. } => Self::MemoryMerge,
            Action::Cop1Memory { .. } => Self::MemoryCoprocessor,
            Action::CheckedArithmetic { .. } => Self::CheckedArithmetic,
            Action::HiLo { .. } => Self::HiLo,
            Action::MoveCop0 { .. }
            | Action::Cop0Nop
            | Action::Tlb(_)
            | Action::Cop1Binary(_)
            | Action::Cop1Unary(_)
            | Action::Cop1Condition(_)
            | Action::Cop1Transfer(_)
            | Action::Cop2Transfer { .. } => Self::CoprocessorOperation,
            Action::Sync => Self::OtherSync,
            Action::Cache { operation, .. } => match operation {
                0 => Self::OtherCacheIndexInvalidateI,
                1 => Self::OtherCacheIndexWritebackInvalidateD,
                4 | 5 => Self::OtherCacheIndexLoadTag,
                8 | 9 => Self::OtherCacheIndexStoreTag,
                0x0d => Self::OtherCacheCreateDirtyD,
                0x10 => Self::OtherCacheHitInvalidateI,
                0x11 => Self::OtherCacheHitInvalidateD,
                0x14 => Self::OtherCacheFillI,
                0x15 => Self::OtherCacheHitWritebackInvalidateD,
                0x18 => Self::OtherCacheHitWritebackI,
                0x19 => Self::OtherCacheHitWritebackD,
                _ => Self::OtherCacheUnknown,
            },
            Action::SoftwareException(SoftwareException::Syscall) => Self::OtherSyscall,
            Action::SoftwareException(SoftwareException::Breakpoint) => Self::OtherBreakpoint,
            Action::SoftwareException(SoftwareException::Trap) => Self::OtherSoftwareTrap,
            Action::ConditionalTrap { .. } => Self::OtherConditionalTrap,
            Action::ExceptionReturn => Self::OtherExceptionReturn,
            _ => Self::OtherOperation,
        }
    }
}

const SIDE_TARGET_LOCATIONS: [&str; 6] = [
    "before_region",
    "backward_inside",
    "self_inside",
    "forward_inside",
    "after_region",
    "invalid_target",
];

pub(super) struct SideLikelyDetail {
    location: usize,
    register_write: bool,
}

impl SideLikelyDetail {
    pub(super) fn classify(
        region: Range<u64>,
        branch_pc: u64,
        target: Option<u64>,
        register_write: bool,
    ) -> Self {
        let location = match target {
            Some(target) if target < region.start => 0,
            Some(target) if target >= region.end => 4,
            Some(target) if target < branch_pc => 1,
            Some(target) if target == branch_pc => 2,
            Some(_) => 3,
            None => 5,
        };
        Self {
            location,
            register_write,
        }
    }
}

pub(super) struct LikelyCounterfactual {
    pub(super) outcomes: [u64; SHADOW_NAMES.len()],
    refusals: [u64; SHAPE_REASONS.len()],
    side_likely: [[u64; 2]; SIDE_TARGET_LOCATIONS.len()],
}

impl LikelyCounterfactual {
    fn new() -> Self {
        Self {
            outcomes: [0; SHADOW_NAMES.len()],
            refusals: [0; SHAPE_REASONS.len()],
            side_likely: [[0; 2]; SIDE_TARGET_LOCATIONS.len()],
        }
    }

    fn record(&mut self, result: Result<Shadow, DecodeRefusal>, detail: Option<SideLikelyDetail>) {
        if let Some(detail) = detail {
            self.side_likely[detail.location][usize::from(detail.register_write)] += 1;
        }
        match result {
            Ok(outcome) => self.outcomes[outcome as usize] += 1,
            Err(reason) => self.refusals[reason as usize] += 1,
        }
    }

    fn print(&self, bucket: &str, stride: u64) {
        let candidates: u64 = self.outcomes.into_iter().chain(self.refusals).sum();
        let values = SHADOW_NAMES
            .into_iter()
            .zip(self.outcomes)
            .chain(shape_reason_counts(self.refusals))
            .filter(|(_, count)| *count > 0)
            .map(|(key, count)| format!("{key}={count}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!(
            "NATIVE_LIKELY_ADMISSION bucket={bucket} stride={stride} candidates={candidates} {values}"
        );
        let side_likely = SIDE_TARGET_LOCATIONS
            .into_iter()
            .zip(self.side_likely)
            .flat_map(|(location, [other, write])| {
                [
                    (location, "register_write", write),
                    (location, "other", other),
                ]
            })
            .filter(|(_, _, count)| *count > 0)
            .map(|(location, slot, count)| format!("{location}_{slot}={count}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("NATIVE_SIDE_LIKELY_DETAIL bucket={bucket} stride={stride} {side_likely}");
    }
}

fn sampled(ordinal: u64, stride: u64) -> bool {
    // Mix the ordinal so a recurring guest path cannot alias a fixed periodic sample.
    let mixed = ordinal.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (mixed ^ (mixed >> 27)).is_multiple_of(stride)
}

const MIN_TICK_ENV: &str = "PINCH64_NATIVE_RSP_ADMISSION_MIN_TICK";

pub(super) struct AdmissionProbe {
    stride: u64,
    pub(super) min_tick: u64,
    pub(super) refused: u64,
    pub(super) reasons: [u64; BOUNDARIES.len()],
    pub(super) running_only: u64,
    pub(super) shadow: [u64; SHADOW_NAMES.len()],
    lengths: [u64; LENGTH_BUCKETS.len()],
    rejected_shapes: [u64; SHAPE_REASONS.len()],
    clear_boundary_shape_refusals: u64,
    pub(super) likely_clear_boundary: LikelyCounterfactual,
    pub(super) likely_rsp_only: LikelyCounterfactual,
}

impl AdmissionProbe {
    pub(super) fn from_environment() -> Option<Self> {
        let stride = env::var("PINCH64_NATIVE_RSP_ADMISSION_PROBE")
            .ok()?
            .parse::<u64>()
            .ok()?;
        if stride == 0 {
            return None;
        }
        let min_tick = match env::var(MIN_TICK_ENV) {
            Ok(value) => value.parse::<u64>().ok(),
            Err(env::VarError::NotPresent) => Some(0),
            Err(env::VarError::NotUnicode(_)) => None,
        };
        let Some(min_tick) = min_tick else {
            eprintln!(
                "Native admission probe disabled: {MIN_TICK_ENV} must be a decimal guest tick"
            );
            return None;
        };
        let mut probe = Self::new(stride);
        probe.min_tick = min_tick;
        Some(probe)
    }

    pub(super) fn new(stride: u64) -> Self {
        Self {
            stride,
            min_tick: 0,
            refused: 0,
            reasons: [0; BOUNDARIES.len()],
            running_only: 0,
            shadow: [0; SHADOW_NAMES.len()],
            lengths: [0; LENGTH_BUCKETS.len()],
            rejected_shapes: [0; SHAPE_REASONS.len()],
            clear_boundary_shape_refusals: 0,
            likely_clear_boundary: LikelyCounterfactual::new(),
            likely_rsp_only: LikelyCounterfactual::new(),
        }
    }

    fn record(&mut self, reasons: [bool; BOUNDARIES.len()]) -> bool {
        self.refused += 1;
        for (total, reason) in self.reasons.iter_mut().zip(reasons) {
            *total += u64::from(reason);
        }
        if !reasons[RSP_RUNNING] || reasons.into_iter().filter(|reason| *reason).count() != 1 {
            return false;
        }
        self.running_only += 1;
        sampled(self.running_only, self.stride)
    }
}

impl Drop for AdmissionProbe {
    fn drop(&mut self) {
        let values = BOUNDARIES
            .into_iter()
            .zip(self.reasons)
            .chain(SHADOW_NAMES.into_iter().zip(self.shadow))
            .chain(LENGTH_BUCKETS.into_iter().zip(self.lengths))
            .chain(shape_reason_counts(self.rejected_shapes))
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!(
            "NATIVE_RSP_ADMISSION stride={} min_tick={} refused={} rsp_running_only={} {}",
            self.stride, self.min_tick, self.refused, self.running_only, values,
        );
        self.likely_clear_boundary
            .print("boundary_clear", self.stride);
        self.likely_rsp_only.print("rsp_only", self.stride);
    }
}

impl Machine {
    pub(super) fn probe_likely_with_clear_boundary(
        &self,
        probe: &mut AdmissionProbe,
        view: &LoopView,
        start: VirtualAddress,
        end: VirtualAddress,
        cop0: &super::super::Cop0,
    ) {
        if self.cpu.time.ticks() < probe.min_tick {
            return;
        }
        probe.clear_boundary_shape_refusals += 1;
        if !sampled(probe.clear_boundary_shape_refusals, probe.stride) || view.leaf.is_some() {
            return;
        }
        let [.., terminal, _] = view.words() else {
            return;
        };
        if matches!(
            IntegerOp::lower(*terminal, Some(cop0)),
            Some(IntegerOp(Action::Branch {
                likely: true,
                link: false,
                ..
            }))
        ) {
            let mut detail = None;
            let result = self.shadow_terminal_likely(view, start, end, cop0, &mut detail);
            probe.likely_clear_boundary.record(result, detail);
        }
    }

    fn shadow_terminal_likely(
        &self,
        view: &LoopView,
        start: VirtualAddress,
        end: VirtualAddress,
        cop0: &super::super::Cop0,
        detail: &mut Option<SideLikelyDetail>,
    ) -> Result<Shadow, DecodeRefusal> {
        // Never publish or compile this plan. Its sole use is preflight classification.
        decode_loop_with_side_detail(view.words(), start, end, cop0, true, Some(detail))
            .map(|region| self.shadow_decoded(region))
    }

    pub(super) fn probe_native_admission(
        &self,
        probe: &mut AdmissionProbe,
        request: &RunRequest,
        retired: u64,
        range: Range<u64>,
        available: u64,
    ) {
        let words = (range.end - range.start) / 4;
        let now = self.cpu.time;
        if now.ticks() < probe.min_tick {
            return;
        }
        let first_tick = now.ticks().saturating_add(1);
        let too_close = |deadline: u64| deadline.saturating_sub(first_tick) < words;
        let cop0 = self.cop0.as_ref().expect("kernel profile");
        let rsp = self.rsp.as_ref();

        if !probe.record([
            request.instruction_budget - retired < words,
            request.event_at.is_some_and(|at| too_close(at.ticks())),
            too_close(cop0.next_timer_tick(now)),
            too_close(self.device_deadline),
            self.devices.is_some(),
            request.stop_at.is_some_and(|pc| range.contains(&pc.0)),
            rsp.is_some_and(crate::rsp::Rsp::cpu_clock_running),
            rsp.is_some_and(crate::rsp::Rsp::cpu_clock_tick_pending),
            rsp.is_some_and(crate::rsp::Rsp::dma_active),
        ]) {
            return;
        }

        if words > MAX_INSTRUCTIONS as u64 {
            probe.shadow[Shadow::Length as usize] += 1;
            let bucket = match words {
                ..=32 => 0,
                33..=48 => 1,
                49..=64 => 2,
                65..=128 => 3,
                _ => 4,
            };
            probe.lengths[bucket] += 1;
            return;
        }
        let start = VirtualAddress(range.start);
        let end = VirtualAddress(range.end);
        match self.shadow_rsp_only(
            &mut probe.likely_rsp_only,
            start,
            end,
            words,
            request.stop_at,
            available,
        ) {
            Ok(shadow) => probe.shadow[shadow as usize] += 1,
            Err(reason) => {
                probe.shadow[Shadow::UnsupportedShape as usize] += 1;
                probe.rejected_shapes[reason as usize] += 1;
            }
        }
    }

    fn shadow_rsp_only(
        &self,
        likely_probe: &mut LikelyCounterfactual,
        start: VirtualAddress,
        end: VirtualAddress,
        caller_len: u64,
        stop_at: Option<VirtualAddress>,
        available: u64,
    ) -> Result<Shadow, DecodeRefusal> {
        let view = match self.peek_native_loop(start, end, caller_len, stop_at, available) {
            Ok(view) => view,
            Err(leaf::Refusal::InstructionView) => return Ok(Shadow::InstructionView),
            Err(leaf::Refusal::ObservationBoundary) => return Ok(Shadow::LeafBoundary),
            Err(leaf::Refusal::Unsupported) => return Ok(Shadow::LeafFraming),
        };
        let cop0 = self.cop0.as_ref().expect("kernel profile");
        let region = view.decode(start, end, cop0);
        if matches!(region, Err(DecodeRefusal::TerminalBranchLikely)) {
            let mut detail = None;
            let result = self.shadow_terminal_likely(&view, start, end, cop0, &mut detail);
            likely_probe.record(result, detail);
        }
        region.map(|region| self.shadow_decoded(region))
    }

    fn shadow_decoded(&self, region: DecodedLoop) -> Shadow {
        match region.data {
            RegionData::None if region.side_exits.is_empty() => Shadow::RegisterOnly,
            RegionData::None => Shadow::RegisterSideExit,
            RegionData::Line(data) => {
                if self
                    .native_line_address(&data)
                    .and_then(|(address, physical, _)| self.dcache.as_ref()?.hit(address, physical))
                    .is_some()
                {
                    Shadow::DataLineReady
                } else {
                    Shadow::DataLineGuard
                }
            }
            RegionData::ReadOnly(inputs) => {
                if self.peek_read_only_leaf(&inputs).is_some() {
                    Shadow::ReadOnlyReady
                } else {
                    Shadow::ReadOnlyGuard
                }
            }
        }
    }
}
