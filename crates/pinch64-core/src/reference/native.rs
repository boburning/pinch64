// SPDX-License-Identifier: GPL-3.0-or-later

use std::{num::NonZeroU32, time::Instant};

use pinch64_native::{CompiledLoop, Loop, LoopExit, Operation, SideExit};

use super::OperatingMode;
use crate::integer_ir::{Action, Binary, DataWidth, Expression, IntegerOp, Operand};
use crate::{
    Access, DelaySlot, GuestTime, Machine, PhysicalAddress, RunRequest, VirtualAddress, dcache,
};

const MAX_INSTRUCTIONS: usize = 24;
const REGION_SLOTS: usize = 32;
mod leaf;
mod probe;
use probe::{DecodeRefusal, SideLikelyDetail};

/// Process-local generated code for the opt-in CPU diagnostic. No entry points
/// are serialized, and every call revalidates the live guest view.
pub struct NativeCpu {
    regions: [Option<CachedRegion>; REGION_SLOTS],
    stats: NativeCpuStats,
    admission_probe: Option<Box<probe::AdmissionProbe>>,
}

impl Default for NativeCpu {
    fn default() -> Self {
        let admission_probe = probe::AdmissionProbe::from_environment().map(Box::new);
        Self {
            regions: [const { None }; REGION_SLOTS],
            stats: NativeCpuStats::default(),
            admission_probe,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCpuStats {
    pub entries: u64,
    pub iterations: u64,
    pub side_exits: u64,
    pub retired: u64,
    pub reference_retired: u64,
    pub reads: u64,
    pub writes: u64,
    pub compiled_regions: u64,
    pub compiled_bytes: u64,
    pub compilation_ns: u128,
    pub changed_code: u64,
    pub unsupported_region: u64,
    pub instruction_view: u64,
    pub data_guard: u64,
    pub observation_boundary: u64,
    pub compile_failure: u64,
}

impl NativeCpu {
    pub fn stats(&self) -> NativeCpuStats {
        self.stats
    }

    pub(super) fn record_reference(&mut self, retired: u64) {
        self.stats.reference_retired += retired;
    }
}

struct CachedRegion {
    start: VirtualAddress,
    end: VirtualAddress,
    words: Box<[u32]>,
    plan: Plan,
}

enum Plan {
    Ready(Box<Region>),
    Unsupported,
    CompileFailed,
}

struct Region {
    data: RegionData,
    side_exits: Box<[PrefixExit]>,
    code: CompiledLoop,
}

enum RegionData {
    None,
    Line(CacheLine),
    ReadOnly(Box<[ReadWord]>),
}

struct CacheLine {
    base: usize,
    displacement: i16,
    span: u8,
    reads: u8,
    writes: u8,
}

#[derive(Clone, Copy)]
struct ReadWord {
    base: usize,
    displacement: i16,
}

struct PrefixExit {
    retired: u8,
    reads: u8,
    target: VirtualAddress,
}

impl Machine {
    pub(super) fn try_native_loop(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        engine: &mut NativeCpu,
    ) -> Option<u64> {
        let start = edge.resume_pc;
        let end = VirtualAddress(edge.branch_pc.0.checked_add(8)?);
        let caller_len = end.0.checked_sub(start.0)? / 4;
        let cop0 = self.cop0.as_ref()?;
        if !start.0.is_multiple_of(4) || cop0.address_mode().0 != OperatingMode::Kernel {
            engine.stats.instruction_view += 1;
            return None;
        }
        let now = self.cpu.time;
        let deadline = self.device_deadline.min(cop0.next_timer_tick(now));
        let deadline = request
            .event_at
            .map_or(deadline, |at| deadline.min(at.ticks()));
        let available = deadline
            .saturating_sub(now.ticks().saturating_add(1))
            .min(request.instruction_budget - retired);
        if available < caller_len
            || self.devices.is_some()
            || self
                .rsp
                .as_ref()
                .is_some_and(|rsp| !rsp.cpu_clock_idle() || rsp.dma_active())
            || request
                .stop_at
                .is_some_and(|pc| (start.0..end.0).contains(&pc.0))
        {
            if let Some(probe) = &mut engine.admission_probe {
                self.probe_native_admission(probe, request, retired, start.0..end.0, available);
            }
            engine.stats.observation_boundary += 1;
            return None;
        }
        if caller_len > MAX_INSTRUCTIONS as u64 {
            engine.stats.unsupported_region += 1;
            return None;
        }
        let view = match self.peek_native_loop(start, end, caller_len, request.stop_at, available) {
            Ok(view) => view,
            Err(leaf::Refusal::InstructionView) => {
                engine.stats.instruction_view += 1;
                return None;
            }
            Err(leaf::Refusal::ObservationBoundary) => {
                engine.stats.observation_boundary += 1;
                return None;
            }
            Err(leaf::Refusal::Unsupported) => {
                engine.stats.unsupported_region += 1;
                return None;
            }
        };
        let elapsed = view.elapsed as u64;
        let words = view.words();
        let cache_slot = ((start.0 >> 2) as usize) % REGION_SLOTS;
        let region_slot = &mut engine.regions[cache_slot];
        if let Some(cached) = region_slot.as_ref()
            && cached.start == start
            && cached.end == end
            && *cached.words != *words
        {
            engine.stats.changed_code += 1;
            *region_slot = None;
        }
        if region_slot
            .as_ref()
            .is_none_or(|cached| cached.start != start || cached.end != end)
        {
            let plan = view
                .decode(start, end, cop0)
                .ok()
                .map_or(Plan::Unsupported, |region| {
                    region.compile(&mut engine.stats)
                });
            *region_slot = Some(CachedRegion {
                start,
                end,
                words: words.into(),
                plan,
            });
        }
        let region = match &region_slot.as_ref().expect("examined region").plan {
            Plan::Ready(region) => region,
            Plan::Unsupported => {
                if let Some(probe) = &mut engine.admission_probe {
                    self.probe_likely_with_clear_boundary(probe, &view, start, end, cop0);
                }
                engine.stats.unsupported_region += 1;
                return None;
            }
            Plan::CompileFailed => {
                engine.stats.compile_failure += 1;
                return None;
            }
        };
        let limit = NonZeroU32::new((available / elapsed).min(u64::from(u32::MAX)) as u32)
            .expect("at least one iteration fits");
        let (iterations, exit) = match &region.data {
            RegionData::Line(data) => {
                let line =
                    self.native_line_address(data)
                        .and_then(|(address, physical, offset)| {
                            Some((self.dcache.as_mut()?.hit_mut(address, physical)?, offset))
                        });
                let Some((line, offset)) = line else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                let (iterations, exit) = region.code.run(
                    &mut self.cpu.gpr,
                    line.native_bytes(data.writes != 0),
                    offset,
                    limit,
                );
                engine.stats.reads += u64::from(data.reads) * u64::from(iterations);
                engine.stats.writes += u64::from(data.writes) * u64::from(iterations);
                (iterations, exit)
            }
            RegionData::None => {
                region
                    .code
                    .run(&mut self.cpu.gpr, &mut [0; dcache::LINE_BYTES], 0, limit)
            }
            RegionData::ReadOnly(inputs) => {
                let Some((iterations, exit)) = self.run_read_only_leaf(inputs, &region.code, limit)
                else {
                    engine.stats.data_guard += 1;
                    return None;
                };
                engine.stats.reads += u64::from(iterations) * inputs.len() as u64;
                (iterations, exit)
            }
        };
        let iterations = u64::from(iterations);
        let mut count = elapsed * iterations;
        self.cpu.pc = match exit {
            LoopExit::BackEdge => start,
            LoopExit::Fallthrough => end,
            LoopExit::SideExit(index) => {
                let prefix = &region.side_exits[usize::from(index)];
                count += u64::from(prefix.retired);
                engine.stats.reads += u64::from(prefix.reads);
                engine.stats.side_exits += 1;
                prefix.target
            }
        };
        // Every retired fetch and access was a cache hit. No other behavior
        // could observe this span, and the next due tick still uses step().
        self.cop0
            .as_mut()
            .expect("kernel profile")
            .advance_without_timer(now, count);
        self.cpu.time = GuestTime::from_ticks(now.ticks() + count);
        self.stall_accrued = 0;
        engine.stats.entries += 1;
        engine.stats.iterations += iterations;
        engine.stats.retired += count;
        Some(count)
    }

    fn peek_native_loop(
        &self,
        start: VirtualAddress,
        end: VirtualAddress,
        caller_len: u64,
        stop_at: Option<VirtualAddress>,
        available: u64,
    ) -> Result<LoopView, leaf::Refusal> {
        let cop0 = self.cop0.as_ref().expect("kernel profile");
        let mut words = [0; MAX_INSTRUCTIONS];
        let (caller_words, leaf_words) = words.split_at_mut(caller_len as usize);
        let fetch = |address| {
            Self::cached_kernel_physical(cop0, address, Access::Fetch)
                .and_then(|physical| self.icache.as_ref()?.read(address, physical))
        };
        for (index, word) in caller_words.iter_mut().enumerate() {
            let address = VirtualAddress(start.0 + (index as u64) * 4);
            *word = fetch(address).ok_or(leaf::Refusal::InstructionView)?;
        }
        let mut leaf = None;
        let mut elapsed = caller_len as usize;
        if let [call, _, _, _] = *caller_words
            && call >> 26 == 3
        {
            let entry = crate::integer_ir::direct_jump_target(start, call & 0x03ff_ffff);
            let count = leaf::read_words(entry, start.0..end.0, stop_at, leaf_words, fetch)?;
            leaf = Some(entry);
            elapsed += count;
        }
        if available < elapsed as u64 {
            return Err(leaf::Refusal::ObservationBoundary);
        }
        Ok(LoopView {
            words,
            caller_len: caller_len as usize,
            elapsed,
            leaf,
        })
    }

    fn native_line_address(
        &self,
        data: &CacheLine,
    ) -> Option<(VirtualAddress, PhysicalAddress, u8)> {
        let address = VirtualAddress(
            self.cpu.gpr[data.base].wrapping_add_signed(i64::from(data.displacement)),
        );
        let offset = (address.0 as u8) & (dcache::LINE_BYTES as u8 - 1);
        let access = if data.writes == 0 {
            Access::Load
        } else {
            Access::Store
        };
        let cop0 = self.cop0.as_ref().expect("kernel profile");
        // The invariant base and one-line span keep all words in one TLB
        // page. Store translation checks Dirty as well as load permission.
        // Refuse faults or misses before committing the first instruction.
        let physical = Self::cached_kernel_physical(cop0, address, access).filter(|physical| {
            offset.is_multiple_of(4)
                && usize::from(offset + data.span) <= dcache::LINE_BYTES
                && cop0.watch_lo & 3 == 0
                && !self.mi_repeat_active()
                && !self.mi_upper_active()
                && self
                    .rdram_map()
                    .range(*physical, usize::from(data.span))
                    .is_some()
        })?;
        Some((address, physical, offset))
    }
}

struct LoopView {
    words: [u32; MAX_INSTRUCTIONS],
    caller_len: usize,
    elapsed: usize,
    leaf: Option<VirtualAddress>,
}

impl LoopView {
    fn words(&self) -> &[u32] {
        &self.words[..self.elapsed]
    }

    fn decode(
        &self,
        start: VirtualAddress,
        end: VirtualAddress,
        cop0: &super::Cop0,
    ) -> Result<DecodedLoop, DecodeRefusal> {
        if let Some(entry) = self.leaf {
            let (caller, leaf) = self.words().split_at(self.caller_len);
            leaf::decode(caller, start, leaf, entry, cop0).ok_or(DecodeRefusal::LeafShape)
        } else {
            decode_loop(self.words(), start, end, cop0, false)
        }
    }
}

struct DecodedLoop {
    operations: Vec<Operation>,
    condition: Expression,
    take_when_true: bool,
    data: RegionData,
    side_exits: Vec<(SideExit, PrefixExit)>,
}

impl DecodedLoop {
    fn compile(self, stats: &mut NativeCpuStats) -> Plan {
        let (delay_slot, body) = self.operations.split_last().expect("loop has a slot");
        let (side_exits, prefixes): (Vec<_>, Vec<_>) = self.side_exits.into_iter().unzip();
        let begin = Instant::now();
        let compiled = CompiledLoop::compile(Loop {
            body,
            condition: lower_expression(self.condition),
            take_when_true: self.take_when_true,
            delay_slot: *delay_slot,
            side_exits: &side_exits,
        });
        stats.compilation_ns += begin.elapsed().as_nanos();
        let Ok(code) = compiled else {
            return Plan::CompileFailed;
        };
        stats.compiled_regions += 1;
        stats.compiled_bytes += code.code_bytes() as u64;
        Plan::Ready(Box::new(Region {
            data: self.data,
            side_exits: prefixes.into(),
            code,
        }))
    }
}

fn decode_loop(
    words: &[u32],
    start: VirtualAddress,
    end: VirtualAddress,
    cop0: &super::Cop0,
    shadow_terminal_likely: bool,
) -> Result<DecodedLoop, DecodeRefusal> {
    decode_loop_with_side_detail(words, start, end, cop0, shadow_terminal_likely, None)
}

fn decode_loop_with_side_detail(
    words: &[u32],
    start: VirtualAddress,
    end: VirtualAddress,
    cop0: &super::Cop0,
    shadow_terminal_likely: bool,
    mut detail: Option<&mut Option<SideLikelyDetail>>,
) -> Result<DecodedLoop, DecodeRefusal> {
    let [body @ .., branch, slot] = words else {
        return Err(DecodeRefusal::TerminalOther);
    };
    let terminal = IntegerOp::lower(*branch, Some(cop0));
    let Some(IntegerOp(Action::Branch {
        condition,
        take_when_true,
        likely,
        link: false,
        displacement,
    })) = terminal
    else {
        return Err(match terminal.map(|operation| operation.0) {
            Some(Action::DirectJump { .. }) => DecodeRefusal::TerminalDirectJump,
            Some(Action::RegisterJump { .. }) => DecodeRefusal::TerminalRegisterJump,
            Some(Action::Branch {
                likely: true,
                link: true,
                ..
            }) => DecodeRefusal::TerminalBranchLikelyLink,
            Some(Action::Branch { .. }) => DecodeRefusal::TerminalBranchLink,
            _ => DecodeRefusal::TerminalOther,
        });
    };
    if likely && !shadow_terminal_likely {
        return Err(DecodeRefusal::TerminalBranchLikely);
    }
    let target = end
        .0
        .wrapping_sub(4)
        .wrapping_add_signed(i64::from(displacement) * 4);
    if target != start.0 {
        return Err(DecodeRefusal::TerminalTarget);
    }

    let mut operations = body
        .iter()
        .chain([slot])
        .map(|&word| {
            IntegerOp::lower(word, Some(cop0)).ok_or_else(|| DecodeRefusal::unlowered(word))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if likely && !matches!(operations.last(), Some(IntegerOp(Action::Write { .. }))) {
        return Err(DecodeRefusal::TerminalLikelySlot);
    }
    let side_exit = if let Some(index) = operations
        .iter()
        .position(|op| matches!(op.0, Action::Branch { .. }))
    {
        // Leave a real body instruction for the slot. The terminal branch
        // and its slot cannot serve as a nested branch's delay slot.
        if index + 1 >= body.len() {
            return Err(DecodeRefusal::SideInvalidSlot);
        }
        let IntegerOp(Action::Branch {
            condition,
            take_when_true,
            likely,
            link,
            displacement,
        }) = operations.remove(index)
        else {
            unreachable!("found the first side branch");
        };
        let target = side_branch_target(index, start, end, likely, link, displacement);
        if let (Err(DecodeRefusal::SideLikely), Some(detail)) = (&target, detail.as_deref_mut()) {
            *detail = Some(describe_side_likely(
                start,
                end,
                index,
                displacement,
                &operations[index],
            ));
        }
        let target = target?;
        let branch = SideExit {
            operation: index,
            condition: lower_expression(condition),
            take_when_true,
            execute_slot: true,
        };
        let prefix = PrefixExit {
            retired: index as u8 + 2,
            reads: 0,
            target,
        };
        Some((branch, prefix))
    } else {
        None
    };
    let mut registers_written = 0u32;
    let mut base_register = None;
    let mut min_displacement = i16::MAX;
    let mut max_displacement = i16::MIN;
    let mut reads = 0;
    let mut writes = 0;
    let mut arithmetic = false;
    for (index, op) in operations.iter().enumerate() {
        let (base, displacement) = match op.0 {
            Action::Write { output, .. } => {
                arithmetic |= output != 0;
                registers_written |= 1 << output;
                continue;
            }
            Action::Load {
                output,
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                unsigned: false,
            } => {
                reads += 1;
                registers_written |= 1 << output;
                (base, displacement)
            }
            Action::Store {
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                ..
            } => {
                writes += 1;
                (base, displacement)
            }
            Action::Branch { .. } | Action::DirectJump { .. } | Action::RegisterJump { .. } => {
                let first = side_exit.as_ref().map(|(exit, _)| exit);
                return Err(classify_unhandled_control(
                    &operations,
                    index,
                    first,
                    body.len(),
                    start,
                    end,
                    detail,
                ));
            }
            ref action => return Err(DecodeRefusal::unsupported_action(action)),
        };
        if *base_register.get_or_insert(base) != base {
            return Err(DecodeRefusal::MemoryMultipleBases);
        }
        if displacement.rem_euclid(4) != 0 {
            return Err(DecodeRefusal::MemoryDisplacement);
        }
        min_displacement = min_displacement.min(displacement);
        max_displacement = max_displacement.max(displacement);
    }
    if !arithmetic {
        return Err(DecodeRefusal::NoArithmetic);
    }
    let data = if let Some(base) = base_register {
        let width = i32::from(max_displacement) - i32::from(min_displacement) + 4;
        if side_exit.is_some() {
            return Err(DecodeRefusal::MemorySideExit);
        }
        if registers_written & (1 << base) != 0 {
            return Err(DecodeRefusal::MemoryBaseWritten);
        }
        if width > dcache::LINE_BYTES as i32 {
            return Err(DecodeRefusal::MemorySpan);
        }
        RegionData::Line(CacheLine {
            base,
            displacement: min_displacement,
            span: width as u8,
            reads,
            writes,
        })
    } else {
        RegionData::None
    };
    let operations = operations
        .into_iter()
        .map(|op| match op.0 {
            Action::Write { output, expression } => Operation::Write {
                output,
                expression: lower_expression(expression),
            },
            Action::Load {
                output,
                displacement,
                ..
            } => Operation::LoadWord {
                output,
                offset: (displacement - min_displacement) as u8,
            },
            Action::Store {
                source,
                displacement,
                ..
            } => Operation::StoreWord {
                source: lower_operand(source),
                offset: (displacement - min_displacement) as u8,
            },
            _ => unreachable!("validated loop operations"),
        })
        .collect();
    Ok(DecodedLoop {
        operations,
        condition,
        take_when_true,
        data,
        side_exits: side_exit.into_iter().collect(),
    })
}

fn side_branch_target(
    index: usize,
    start: VirtualAddress,
    end: VirtualAddress,
    likely: bool,
    link: bool,
    displacement: i16,
) -> Result<VirtualAddress, DecodeRefusal> {
    match (likely, link) {
        (true, true) => return Err(DecodeRefusal::SideLikelyLink),
        (true, false) => return Err(DecodeRefusal::SideLikely),
        (false, true) => return Err(DecodeRefusal::SideLink),
        (false, false) => {}
    }
    let target =
        side_target_address(index, start, displacement).ok_or(DecodeRefusal::SideOtherControl)?;
    if target < start.0 {
        Err(DecodeRefusal::SideTargetBeforeRegion)
    } else if target < end.0 {
        Err(DecodeRefusal::SideTargetInRegion)
    } else {
        Ok(VirtualAddress(target))
    }
}

fn side_target_address(index: usize, start: VirtualAddress, displacement: i16) -> Option<u64> {
    (start.0 + (index as u64 + 1) * 4).checked_add_signed(i64::from(displacement) * 4)
}

fn describe_side_likely(
    start: VirtualAddress,
    end: VirtualAddress,
    original_index: usize,
    displacement: i16,
    slot: &IntegerOp,
) -> SideLikelyDetail {
    SideLikelyDetail::classify(
        start.0..end.0,
        start.0 + (original_index as u64) * 4,
        side_target_address(original_index, start, displacement),
        matches!(slot.0, Action::Write { .. }),
    )
}

fn classify_unhandled_control(
    operations: &[IntegerOp],
    index: usize,
    first: Option<&SideExit>,
    body_len: usize,
    start: VirtualAddress,
    end: VirtualAddress,
    detail: Option<&mut Option<SideLikelyDetail>>,
) -> DecodeRefusal {
    // The first branch was removed from the vector, so its index now denotes its slot.
    if first.is_some_and(|exit| index == exit.operation) {
        return DecodeRefusal::SideInvalidSlot;
    }
    let Action::Branch {
        likely,
        link,
        displacement,
        ..
    } = operations[index].0
    else {
        return DecodeRefusal::SideOtherControl;
    };
    let original_index = index + usize::from(first.is_some_and(|exit| index >= exit.operation));
    if original_index + 1 >= body_len {
        return DecodeRefusal::SideInvalidSlot;
    }
    if let Err(reason) = side_branch_target(original_index, start, end, likely, link, displacement)
    {
        return reason;
    }
    if matches!(
        operations[index + 1].0,
        Action::Branch { .. } | Action::DirectJump { .. } | Action::RegisterJump { .. }
    ) {
        return DecodeRefusal::SideInvalidSlot;
    }
    DecodeRefusal::SideMultipleForwardExits
}

fn lower_operand(operand: Operand) -> pinch64_native::Operand {
    match operand {
        Operand::Constant(value) => pinch64_native::Operand::Immediate(value),
        Operand::Register(index) => pinch64_native::Operand::Register(index),
    }
}

fn lower_expression(expression: Expression) -> pinch64_native::Expression {
    use pinch64_native::{Binary as Native, Expression as NativeExpression};
    let (binary, left, right) = match expression {
        Expression::Value(value) => return NativeExpression::Value(lower_operand(value)),
        Expression::Binary(binary, left, right) => (binary, left, right),
    };
    let binary = match binary {
        Binary::Equal => Native::Equal,
        Binary::SignedLessThan => Native::SignedLessThan,
        Binary::UnsignedLessThan => Native::UnsignedLessThan,
        Binary::And => Native::And,
        Binary::Or => Native::Or,
        Binary::Xor => Native::Xor,
        Binary::Nor => Native::Nor,
        Binary::WordAdd => Native::WordAdd,
        Binary::WordSubtract => Native::WordSubtract,
        Binary::DoublewordAdd => Native::DoublewordAdd,
        Binary::DoublewordSubtract => Native::DoublewordSubtract,
        Binary::WordShiftLeft => Native::WordShiftLeft,
        Binary::WordShiftRightLogical => Native::WordShiftRightLogical,
        Binary::WordShiftRightArithmetic => Native::WordShiftRightArithmetic,
        Binary::DoublewordShiftLeft => Native::DoublewordShiftLeft,
        Binary::DoublewordShiftRightLogical => Native::DoublewordShiftRightLogical,
        Binary::DoublewordShiftRightArithmetic => Native::DoublewordShiftRightArithmetic,
    };
    NativeExpression::Binary(binary, lower_operand(left), lower_operand(right))
}

#[cfg(test)]
#[path = "native_tests.rs"]
mod tests;
