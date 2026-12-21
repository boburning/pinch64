// SPDX-License-Identifier: GPL-3.0-or-later

//! Guarded prefixes with conditional side exits and an optional backedge.

use super::{
    AbiParam, Allocation, CompileError, Expression, FunctionBuilder, FunctionBuilderContext, HI,
    InstBuilder, IntCC, LO, MemFlagsData, Module, Operand, REGISTER_COUNT, RegisterSet, Value,
    emit_expression, emit_operand, emit_word_product, finish_code, host_module, types,
};
use cranelift_codegen::ir::{StackSlotData, StackSlotKind};

#[derive(Clone, Copy)]
pub enum CheckedArithmetic {
    WordAdd,
    WordSubtract,
    DoublewordAdd,
    DoublewordSubtract,
}

#[derive(Clone, Copy)]
pub enum Step {
    /// Sample before the slot, then exit on the selected outcome.
    /// Otherwise continue into the following steps.
    Guard {
        condition: Expression,
        exit_when: bool,
        /// Allow a prefix ending before the branch or after its slot.
        allow_prefix: bool,
        /// A likely branch: when the guard does not exit, its slot is
        /// discarded. The run then counts one word less and one clock
        /// more than the exit positions after the slot say.
        annul: bool,
    },
    /// Exit after the decision if the slot is annulled.
    Likely {
        condition: Expression,
        take_when: bool,
    },
    /// Sample a synchronous handler before the final slot. A nonzero
    /// value is true. For a likely branch, execute the slot only when
    /// the predicate equals the supplied polarity.
    Test {
        tag: u32,
        likely: Option<bool>,
    },
    /// Publish the link register before the final slot and report a taken exit.
    Call {
        link: u64,
    },
    /// Publish the link register of a call that the block follows into its
    /// callee. A cut may stop before the call or after its slot.
    Link {
        link: u64,
    },
    /// Sample before executing the single remaining step. The core owns
    /// two successor PCs. On a direct self-edge it can authorize
    /// another pass for one of the predicate values.
    Branch {
        condition: Expression,
        repeat_when: Option<bool>,
    },
    MultiplyWord {
        left: Operand,
        right: Operand,
        signed: bool,
    },
    ReadHi {
        output: usize,
    },
    ReadLo {
        output: usize,
    },
    Write {
        output: usize,
        expression: Expression,
    },
    /// Exit before the step on signed overflow, even for output zero.
    Checked {
        output: usize,
        operation: CheckedArithmetic,
        left: Operand,
        right: Operand,
    },
    Load {
        output: usize,
        address: Expression,
        tag: u32,
    },
    /// Like Load, but pass the current destination value to the handler.
    /// A refused operation leaves the destination unchanged.
    MergeLoad {
        output: usize,
        address: Expression,
        tag: u32,
    },
    /// A synchronous core operation with no GPR output. The handler
    /// receives its argument in the same position as a transfer address.
    Effect {
        argument: Expression,
        tag: u32,
    },
    Store {
        source: Operand,
        address: Expression,
        tag: u32,
    },
}

type Transfer<F> = extern "C" fn(&mut F, u32, u32, u64, &mut u64) -> u32;
type Entry<F> =
    unsafe extern "C" fn(*mut u64, &mut F, &Handlers<F>, u32, *mut u64, *mut u64, u64) -> u64;

// The core's integer loads and stores have fixed six-bit tags. Give
// their synchronous handlers a constant tag so LLVM can combine the
// alignment, access and width checks. Other tags, including per-block
// COP1 indices, retain the original dynamic call.
const GENERIC: u32 = u32::MAX;
const FALLBACK: usize = 32;
type Handlers<F> = [Transfer<F>; FALLBACK + 1];

const fn transfer_slot(tag: u32) -> usize {
    match tag {
        0x20..=0x3f => (tag - 0x20) as usize,
        _ => FALLBACK,
    }
}

const fn handlers<F>() -> Handlers<F>
where
    F: FnMut(u32, u32, u64, u64) -> Option<u64>,
{
    // The native ABI represents a function pointer as one pointer word.
    const {
        assert!(size_of::<Transfer<F>>() == size_of::<usize>());
        assert!(align_of::<Transfer<F>>() >= align_of::<usize>());
    }
    let mut table = [transfer::<F, GENERIC> as Transfer<F>; FALLBACK + 1];
    macro_rules! specialize {
        ($($tag:literal),+) => {
            $(table[transfer_slot($tag)] = transfer::<F, $tag>;)+
        };
    }
    specialize!(
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2b, 0x37, 0x3f
    );
    table
}

#[derive(Clone, Copy)]
pub enum BlockLimit {
    /// Zero omits the terminal decision and slot.
    Passes(u16),
    /// Run one prefix ending before a guard or after its slot.
    GuardBoundary(usize),
}

/// The main span and its alternates together.
pub const MAX_STEPS: usize = 128;
/// Steps in the main span, where cuts can stop a run.
pub const MAX_MAIN: usize = 64;
pub const MAX_ALTERNATES: usize = 16;

/// The other side of a main-span guard, compiled in the same function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alternate {
    /// Index of the `Step::Guard` in the main span.
    pub guard: usize,
    /// Index in `steps` of the alternate's first step.
    pub start: usize,
    /// Continue in the main span after the alternate's last step
    /// instead of exiting there.
    pub rejoin: Option<Rejoin>,
}

/// An edge from the end of an alternate back into the main span, at an
/// earlier word (a loop) or a later one (a merge). Exit positions in the
/// main span describe the route along the main span. The edge adds the
/// difference between its route and that one to the run's adjustments,
/// and is taken only while they stay within the run's slack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejoin {
    /// Step index of the next step, in any span.
    pub target: usize,
    /// Retired words and clocks on this route minus those that the
    /// target's exit position counts.
    pub retired: i32,
    pub clocks: i32,
}

/// What a run may spend beyond the worst case of its exit positions:
/// retired words, and retired words plus clocks. Only rejoins spend it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slack {
    pub retired: u16,
    pub ticks: u16,
}

// Reuse the scalar pass limit. No complete-pass count can request a cut.
const GUARD_BOUNDARY: u32 = 1 << 16;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct BlockProgress {
    /// Complete passes before the final (possibly empty) prefix.
    pub prior_passes: u16,
    /// Retired steps in the final pass only.
    pub retired: usize,
    /// Predicate sampled by the most recently retired branch, even
    /// when its slot refused a transfer. A call reports true. False before
    /// the first branch or call.
    pub condition: bool,
    /// Retired words and clocks that rejoins added to the static counts
    /// of the exit position. Zero without rejoins.
    pub retired_adjust: i32,
    pub clock_adjust: i32,
}

// The low bits count at most 32 retirements. Keep the sampled predicate
// in the same scalar return value through a possible slot side exit.
// The upper half counts earlier passes. A refused first transfer
// after several complete passes is distinct from a full final pass.
const CONDITION: u32 = 1 << 15;

fn progress(
    builder: &mut FunctionBuilder,
    prior: Option<Value>,
    retired: usize,
    flag: Option<Value>,
) -> Value {
    let count = match prior {
        Some(high) => builder.ins().bor_imm_u(high, retired as i64),
        None => builder.ins().iconst(types::I32, retired as i64),
    };
    match flag {
        Some(bit) => builder.ins().bor(count, bit),
        None => count,
    }
}

extern "C" fn transfer<F, const TAG: u32>(
    memory: &mut F,
    tag: u32,
    position: u32,
    address: u64,
    operand: &mut u64,
) -> u32
where
    F: FnMut(u32, u32, u64, u64) -> Option<u64>,
{
    let tag = if TAG == GENERIC { tag } else { TAG };
    match memory(tag, position, address, *operand) {
        Some(value) => {
            *operand = value;
            1
        }
        None => 0,
    }
}

pub struct CompiledBlock {
    _allocation: Allocation,
    entry: *const u8,
    code_bytes: usize,
    repeats: bool,
    guard_boundaries: u64,
}

impl CompiledBlock {
    pub fn compile(steps: &[Step]) -> Result<Self, CompileError> {
        Self::compile_region(steps, &[])
    }

    /// Compile a main span followed by alternate spans. Each alternate
    /// starts at `start` in `steps` and runs to the next one or the end.
    /// A guard named by an alternate continues into it instead of
    /// exiting, but only in a full run (`BlockLimit::Passes` above zero).
    /// Progress counts positions: an exit after `k` words of alternate
    /// `i` reports `start + i + 1 + k`, so every position names one exit.
    pub fn compile_region(steps: &[Step], alternates: &[Alternate]) -> Result<Self, CompileError> {
        let main = alternates.first().map_or(steps.len(), |a| a.start);
        if main == 0 || main > MAX_MAIN || steps.len() > MAX_STEPS {
            return Err("invalid block length".into());
        }
        let mut span_ends = [steps.len(); MAX_ALTERNATES + 1];
        if alternates.len() > MAX_ALTERNATES {
            return Err("too many alternate spans".into());
        }
        for (i, alternate) in alternates.iter().enumerate() {
            span_ends[i] = alternate.start;
        }
        let span_end = |index: usize| {
            *span_ends
                .iter()
                .find(|&&end| index < end)
                .expect("index within the steps")
        };
        for (i, alternate) in alternates.iter().enumerate() {
            let end = alternates.get(i + 1).map_or(steps.len(), |a| a.start);
            // The guard is in an earlier span, with its slot and a
            // successor there.
            if (alternate.start >= end && alternate.rejoin.is_none())
                || alternate.start > end
                || alternate.guard >= alternate.start
                || alternate.guard + 2 > span_end(alternate.guard)
                || !matches!(steps[alternate.guard], Step::Guard { .. })
                || alternates[..i].iter().any(|a| a.guard == alternate.guard)
            {
                return Err("an alternate needs an earlier guard and its own words".into());
            }
            if let Some(rejoin) = alternate.rejoin {
                let target = rejoin.target;
                // Arrive before an ordinary step of any span: not a slot,
                // and not the step whose exit tests a guard.
                let before = |n: usize| target.checked_sub(n).map(|k| steps[k]);
                let follows_transfer = matches!(
                    before(1),
                    Some(
                        Step::Guard { .. }
                            | Step::Link { .. }
                            | Step::Branch { .. }
                            | Step::Likely { .. }
                            | Step::Call { .. }
                            | Step::Test { .. }
                    )
                ) || matches!(before(2), Some(Step::Guard { .. }));
                // The alternate's last step continues: no terminal transfer.
                let last = (alternate.start < end).then(|| steps[end - 1]);
                if target >= steps.len()
                    || follows_transfer
                    || matches!(
                        last,
                        Some(
                            Step::Branch { .. }
                                | Step::Likely { .. }
                                | Step::Call { .. }
                                | Step::Test { .. }
                        )
                    )
                {
                    return Err("a rejoin needs an ordinary step".into());
                }
            }
        }
        let annuls = steps
            .iter()
            .any(|step| matches!(step, Step::Guard { annul: true, .. }));
        let rejoins = annuls || alternates.iter().any(|a| a.rejoin.is_some());
        let mut repeat = None;
        let mut guard_boundaries = 0;
        let mut uses_hi_lo = false;
        let mut used = RegisterSet::default();
        for (index, &step) in steps.iter().enumerate() {
            match step {
                Step::Guard {
                    condition,
                    allow_prefix,
                    ..
                } => {
                    // A guard can end its span: it then leaves either
                    // way, unless its side continues in an alternate.
                    if index + 2 > span_end(index)
                        || matches!(
                            steps[index + 1],
                            Step::Guard { .. }
                                | Step::Branch { .. }
                                | Step::Likely { .. }
                                | Step::Test { .. }
                                | Step::Call { .. }
                                | Step::Link { .. }
                        )
                    {
                        return Err("a guard needs a non-branch slot".into());
                    }
                    if allow_prefix && index < main {
                        guard_boundaries |= 1 << index;
                        if index + 2 < MAX_MAIN {
                            guard_boundaries |= 1 << (index + 2);
                        }
                    }
                    used.expression(condition)?;
                }
                Step::Link { .. } => {
                    if index + 2 >= span_end(index)
                        || matches!(
                            steps[index + 1],
                            Step::Guard { .. }
                                | Step::Branch { .. }
                                | Step::Likely { .. }
                                | Step::Test { .. }
                                | Step::Call { .. }
                                | Step::Link { .. }
                        )
                    {
                        return Err(
                            "a followed call needs a non-branch slot and a successor".into()
                        );
                    }
                    // A cut before a call at the entry would retire nothing.
                    if index < main {
                        guard_boundaries |= (u64::from(index > 0) << index) | (1 << (index + 2));
                    }
                }
                Step::Likely { condition, .. } => {
                    if index + 2 != span_end(index) {
                        return Err("a likely branch needs exactly one slot".into());
                    }
                    used.expression(condition)?;
                }
                Step::Call { .. } | Step::Test { .. } => {
                    if index + 2 != span_end(index) {
                        return Err("a terminal transfer needs exactly one slot".into());
                    }
                }
                Step::Branch {
                    condition,
                    repeat_when,
                } => {
                    repeat = repeat_when;
                    if index + 2 != span_end(index) || (repeat.is_some() && !alternates.is_empty())
                    {
                        return Err("a terminal branch needs exactly one slot".into());
                    }
                    used.expression(condition)?;
                }
                Step::MultiplyWord { left, right, .. } => {
                    used.operand(left)?;
                    used.operand(right)?;
                    uses_hi_lo = true;
                }
                Step::ReadHi { output } | Step::ReadLo { output } => {
                    used.operand(Operand::Register(output))?;
                    uses_hi_lo = true;
                }
                Step::Checked {
                    output,
                    left,
                    right,
                    ..
                } => {
                    used.operand(Operand::Register(output))?;
                    used.operand(left)?;
                    used.operand(right)?;
                }
                Step::Write { output, expression }
                | Step::MergeLoad {
                    output,
                    address: expression,
                    ..
                }
                | Step::Load {
                    output,
                    address: expression,
                    ..
                } => {
                    used.operand(Operand::Register(output))?;
                    used.expression(expression)?;
                }
                Step::Effect { argument, .. } => used.expression(argument)?,
                Step::Store {
                    source, address, ..
                } => {
                    used.operand(source)?;
                    used.expression(address)?;
                }
            }
        }
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("live module");
        let target = module.target_config();
        let ptr = target.pointer_type();
        let mut context = module.make_context();
        let mut signature = module.make_signature();
        signature
            .params
            .extend([ptr, ptr, ptr, types::I32, ptr, ptr, types::I64].map(AbiParam::new));
        signature.returns.push(AbiParam::new(types::I64));
        let id = module
            .declare_anonymous_function(&signature)
            .map_err(|e| e.to_string())?;
        context.func.signature = signature;
        let mut access = module.make_signature();
        access
            .params
            .extend([ptr, types::I32, types::I32, types::I64, ptr].map(AbiParam::new));
        access.returns.push(AbiParam::new(types::I32));

        let mut frontend = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
        let signature = builder.import_signature(access);
        // A single initialized, 8-byte aligned scalar for synchronous transfers.
        let slot =
            builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let entry = builder.create_block();
        let exit = builder.create_block();
        let retired = builder.append_block_param(exit, types::I32);
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let [registers, memory, table, pass_limit, hi, lo, slack] =
            builder.block_params(entry).try_into().expect("signature");
        // Rejoins accumulate what their routes add to the static counts.
        let adjust = rejoins.then(|| {
            let zero = builder.ins().iconst(types::I32, 0);
            let retired = builder.declare_var(types::I32);
            let clocks = builder.declare_var(types::I32);
            builder.def_var(retired, zero);
            builder.def_var(clocks, zero);
            let low = builder.ins().ireduce(types::I32, slack);
            let high = builder.ins().ushr_imm_u(slack, 32);
            let high = builder.ins().ireduce(types::I32, high);
            (retired, clocks, low, high)
        });
        let targets: Vec<_> = (0..steps.len())
            .map(|index| {
                alternates
                    .iter()
                    .any(|a| a.rejoin.is_some_and(|r| r.target == index))
                    .then(|| builder.create_block())
            })
            .collect();
        let variables = used.variables(&mut builder, registers, false);
        if uses_hi_lo {
            // Separate live locations keep GPR writes in place across short exits.
            for (index, address) in [(HI, hi), (LO, lo)] {
                let value = builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), address, 0);
                builder.def_var(variables[index], value);
            }
        }
        // The guest GPR variables are live across the backedge. Keep
        // the counter separate from the predicate sampled before the slot.
        let header = repeat.map(|when| {
            let block = builder.create_block();
            let pass = builder.append_block_param(block, types::I32);
            let zero = builder.ins().iconst(types::I32, 0);
            builder.ins().jump(block, &[zero.into()]);
            builder.switch_to_block(block);
            (block, pass, when)
        });
        let prior = header.map(|(_, pass, _)| builder.ins().ishl_imm_u(pass, 16));
        let mut flag = None;
        // An alternate continues a full run with the guard's predicate.
        let spans: Vec<_> = alternates.iter().map(|_| builder.create_block()).collect();
        let full_run = (!alternates.is_empty()).then(|| {
            let some = builder.ins().icmp_imm_u(IntCC::NotEqual, pass_limit, 0);
            let below = builder.ins().icmp_imm_u(
                IntCC::UnsignedLessThan,
                pass_limit,
                i64::from(GUARD_BOUNDARY),
            );
            builder.ins().band(some, below)
        });
        let mut guard_flags = vec![None; steps.len()];
        // Positions in alternate `i` are offset by `i + 1`.
        let mut span = 0;

        // End the current span at `index`: exit, or rejoin the main span.
        let close = |builder: &mut FunctionBuilder, span: usize, index: usize, flag| {
            let done = progress(builder, prior, index + span, flag);
            let rejoin = span.checked_sub(1).and_then(|i| alternates[i].rejoin);
            let (Some(rejoin), Some((retired, clocks, retired_room, tick_room))) = (rejoin, adjust)
            else {
                builder.ins().jump(exit, &[done.into()]);
                return;
            };
            let r = builder.use_var(retired);
            let c = builder.use_var(clocks);
            let r = builder.ins().iadd_imm_u(r, i64::from(rejoin.retired));
            let c = builder.ins().iadd_imm_u(c, i64::from(rejoin.clocks));
            let ticks = builder.ins().iadd(r, c);
            let fits = builder
                .ins()
                .icmp(IntCC::SignedLessThanOrEqual, r, retired_room);
            let in_time = builder
                .ins()
                .icmp(IntCC::SignedLessThanOrEqual, ticks, tick_room);
            let take = builder.ins().band(fits, in_time);
            let go = builder.create_block();
            builder.ins().brif(take, go, &[], exit, &[done.into()]);
            builder.switch_to_block(go);
            builder.def_var(retired, r);
            builder.def_var(clocks, c);
            builder
                .ins()
                .jump(targets[rejoin.target].expect("rejoin target"), &[]);
        };
        // Leave at `index` after a guard two steps back in this span, or at
        // a cut on the main span.
        let boundary = |builder: &mut FunctionBuilder,
                        index: usize,
                        span: usize,
                        start: usize,
                        flag: Option<Value>| {
            let index_at = index + span;
            // A refused slot has already exited with the pending
            // predicate. Only a completed slot can take the side exit.
            let mut leave = None;
            let mut alternate = None;
            if index >= start + 2
                && let Step::Guard { exit_when, .. } = steps[index - 2]
            {
                alternate = alternates.iter().position(|a| a.guard == index - 2);
                let test = if exit_when {
                    IntCC::NotEqual
                } else {
                    IntCC::Equal
                };
                leave = Some(
                    builder
                        .ins()
                        .icmp_imm_u(test, flag.expect("guard predicate"), 0),
                );
            }
            if span == 0 && index < MAX_MAIN && guard_boundaries & (1 << index) != 0 {
                let stop = builder.ins().icmp_imm_u(
                    IntCC::Equal,
                    pass_limit,
                    i64::from(GUARD_BOUNDARY) + index as i64,
                );
                leave = Some(leave.map_or(stop, |taken| builder.ins().bor(taken, stop)));
            }
            if let Some(leave) = leave {
                let done = progress(builder, prior, index_at, flag);
                let next = builder.create_block();
                if let Some(i) = alternate {
                    // A cut at this boundary still exits. Otherwise the
                    // guard's side continues into its alternate.
                    let side = builder.create_block();
                    builder.ins().brif(leave, side, &[], next, &[]);
                    builder.switch_to_block(side);
                    let at_cut = builder.ins().icmp_imm_u(
                        IntCC::Equal,
                        pass_limit,
                        i64::from(GUARD_BOUNDARY) + index as i64,
                    );
                    let full = full_run.expect("alternates");
                    let continue_ = builder.ins().band_not(full, at_cut);
                    builder
                        .ins()
                        .brif(continue_, spans[i], &[], exit, &[done.into()]);
                } else {
                    builder.ins().brif(leave, exit, &[done.into()], next, &[]);
                }
                builder.switch_to_block(next);
            }
        };
        // End a span at `index`: join a pending annulled slot, then take
        // a guard's exit or side before the span closes.
        let finish = |builder: &mut FunctionBuilder,
                      annulled: &mut Option<cranelift_codegen::ir::Block>,
                      index: usize,
                      span: usize,
                      start: usize,
                      flag: Option<Value>| {
            if let Some(after) = annulled.take() {
                builder.ins().jump(after, &[]);
                builder.switch_to_block(after);
            }
            boundary(builder, index, span, start, flag);
        };
        let mut opened = 0;
        let mut start = 0;
        // The join after an annulling guard's slot.
        let mut annulled = None;
        for (index, &step) in steps.iter().enumerate() {
            while let Some(alternate) = alternates.get(opened).filter(|a| a.start == index) {
                finish(&mut builder, &mut annulled, index, span, start, flag);
                close(&mut builder, span, index, flag);
                builder.switch_to_block(spans[opened]);
                span = opened + 1;
                start = index;
                flag = guard_flags[alternate.guard];
                opened += 1;
            }
            // Run an annulling guard's slot only when the guard exits.
            if index > start
                && let Step::Guard {
                    exit_when,
                    annul: true,
                    ..
                } = steps[index - 1]
                && let Some((retired, clocks, ..)) = adjust
            {
                let test = if exit_when {
                    IntCC::NotEqual
                } else {
                    IntCC::Equal
                };
                let taken = builder
                    .ins()
                    .icmp_imm_u(test, flag.expect("guard predicate"), 0);
                let slot = builder.create_block();
                let skip = builder.create_block();
                let after = builder.create_block();
                builder.ins().brif(taken, slot, &[], skip, &[]);
                builder.switch_to_block(skip);
                let r = builder.use_var(retired);
                let c = builder.use_var(clocks);
                let r = builder.ins().iadd_imm_s(r, -1);
                let c = builder.ins().iadd_imm_u(c, 1);
                builder.def_var(retired, r);
                builder.def_var(clocks, c);
                builder.ins().jump(after, &[]);
                builder.switch_to_block(slot);
                annulled = Some(after);
            } else if let Some(after) = annulled.take() {
                builder.ins().jump(after, &[]);
                builder.switch_to_block(after);
            }
            if let Some(Some(target)) = targets.get(index) {
                // Each route arrives with its own adjustments. No branch
                // decision before this step is still pending.
                builder.ins().jump(*target, &[]);
                builder.switch_to_block(*target);
                flag = None;
            }
            let index_at = index + span;
            boundary(&mut builder, index, span, start, flag);
            if matches!(
                step,
                Step::Branch { .. } | Step::Likely { .. } | Step::Call { .. } | Step::Test { .. }
            ) {
                let prefix = progress(&mut builder, prior, index_at, flag);
                let take = builder.create_block();
                builder
                    .ins()
                    .brif(pass_limit, take, &[], exit, &[prefix.into()]);
                builder.switch_to_block(take);
            }
            let sample = |builder: &mut FunctionBuilder, value, likely: Option<bool>| {
                let yes = builder.ins().icmp_imm_u(IntCC::NotEqual, value, 0);
                let bit = builder.ins().iconst(types::I32, i64::from(CONDITION));
                let zero = builder.ins().iconst(types::I32, 0);
                let flag = builder.ins().select(yes, bit, zero);
                if let Some(take_when) = likely {
                    let done = progress(builder, prior, index_at + 1, Some(flag));
                    let next = builder.create_block();
                    if take_when {
                        builder.ins().brif(yes, next, &[], exit, &[done.into()]);
                    } else {
                        builder.ins().brif(yes, exit, &[done.into()], next, &[]);
                    }
                    builder.switch_to_block(next);
                }
                flag
            };
            let (output, value) = match step {
                Step::Call { link } => {
                    flag = Some(builder.ins().iconst(types::I32, i64::from(CONDITION)));
                    (31, builder.ins().iconst(types::I64, link as i64))
                }
                Step::Branch { condition, .. }
                | Step::Likely { condition, .. }
                | Step::Guard { condition, .. } => {
                    let value = emit_expression(&mut builder, &variables, condition);
                    let likely = match step {
                        Step::Likely { take_when, .. } => Some(take_when),
                        _ => None,
                    };
                    flag = Some(sample(&mut builder, value, likely));
                    if matches!(step, Step::Guard { .. }) {
                        guard_flags[index] = flag;
                    }
                    continue;
                }
                Step::MultiplyWord {
                    left,
                    right,
                    signed,
                } => {
                    let pair = emit_word_product(&mut builder, &variables, left, right, signed);
                    // A later guard can return before either MFHI or MFLO.
                    for ((index, address), value) in [(HI, hi), (LO, lo)].into_iter().zip(pair) {
                        builder.def_var(variables[index], value);
                        builder
                            .ins()
                            .store(MemFlagsData::trusted(), value, address, 0);
                    }
                    continue;
                }
                Step::ReadHi { output } => (output, builder.use_var(variables[HI])),
                Step::ReadLo { output } => (output, builder.use_var(variables[LO])),
                Step::Write { output, expression } => (
                    output,
                    emit_expression(&mut builder, &variables, expression),
                ),
                Step::Link { link } => (31, builder.ins().iconst(types::I64, link as i64)),
                Step::Checked {
                    output,
                    operation,
                    left,
                    right,
                } => {
                    use CheckedArithmetic::*;
                    let word = matches!(operation, WordAdd | WordSubtract);
                    // The upper halves have no bearing on word overflow.
                    let [left, right] = [left, right].map(|operand| {
                        let value = emit_operand(&mut builder, &variables, operand);
                        if word {
                            builder.ins().ireduce(types::I32, value)
                        } else {
                            value
                        }
                    });
                    let (value, overflow) = match operation {
                        WordAdd | DoublewordAdd => builder.ins().sadd_overflow(left, right),
                        WordSubtract | DoublewordSubtract => {
                            builder.ins().ssub_overflow(left, right)
                        }
                    };
                    let completed = progress(&mut builder, prior, index_at, flag);
                    let next = builder.create_block();
                    builder
                        .ins()
                        .brif(overflow, exit, &[completed.into()], next, &[]);
                    builder.switch_to_block(next);
                    let value = if word {
                        builder.ins().sextend(types::I64, value)
                    } else {
                        value
                    };
                    (output, value)
                }
                Step::Load { tag, .. }
                | Step::MergeLoad { tag, .. }
                | Step::Store { tag, .. }
                | Step::Effect { tag, .. }
                | Step::Test { tag, .. } => {
                    let address = match step {
                        Step::Load { address, .. }
                        | Step::MergeLoad { address, .. }
                        | Step::Store { address, .. } => {
                            emit_expression(&mut builder, &variables, address)
                        }
                        Step::Effect { argument, .. } => {
                            emit_expression(&mut builder, &variables, argument)
                        }
                        _ => builder.ins().iconst(types::I64, 0),
                    };
                    // The byte offset is fixed at compilation. No guest
                    // address or register participates in this load.
                    let offset = (transfer_slot(tag) * size_of::<usize>()) as i32;
                    let handler = builder
                        .ins()
                        .load(ptr, MemFlagsData::trusted(), table, offset);
                    let tag = builder.ins().iconst(types::I32, i64::from(tag));
                    // The step's place in the run, in the encoding of
                    // BlockProgress: earlier passes above the retired count.
                    let mut position = progress(&mut builder, prior, index_at, None);
                    if let Some((retired, clocks, ..)) = adjust {
                        // Without passes the upper half carries the clocks
                        // and words that rejoins added before this step.
                        let r = builder.use_var(retired);
                        let c = builder.use_var(clocks);
                        let extra = builder.ins().iadd(r, c);
                        let extra = builder.ins().ishl_imm_u(extra, 16);
                        position = builder.ins().bor(position, extra);
                    }
                    let operand = match step {
                        Step::MergeLoad { output, .. } => builder.use_var(variables[output]),
                        Step::Store { source, .. } => {
                            emit_operand(&mut builder, &variables, source)
                        }
                        _ => builder.ins().iconst(types::I64, 0),
                    };
                    builder.ins().stack_store(ptr, operand, slot, 0);
                    let scratch = builder.ins().stack_addr(ptr, slot, 0);
                    let call = builder.ins().call_indirect(
                        signature,
                        handler,
                        &[memory, tag, position, address, scratch],
                    );
                    let ok = builder.inst_results(call)[0];
                    let completed = progress(&mut builder, prior, index_at, flag);
                    let next = builder.create_block();
                    builder.ins().brif(ok, next, &[], exit, &[completed.into()]);
                    builder.switch_to_block(next);
                    if let Step::Test { likely, .. } = step {
                        let value = builder.ins().stack_load(ptr, types::I64, slot, 0);
                        flag = Some(sample(&mut builder, value, likely));
                        continue;
                    }
                    let (Step::Load { output, .. } | Step::MergeLoad { output, .. }) = step else {
                        continue;
                    };
                    (output, builder.ins().stack_load(ptr, types::I64, slot, 0))
                }
            };
            if output != 0 {
                builder.def_var(variables[output], value);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    value,
                    registers,
                    (output * 8) as i32,
                );
            }
        }
        if !alternates.is_empty() {
            // The last span, then any empty alternates after it.
            let end = steps.len();
            while let Some(alternate) = alternates.get(opened) {
                finish(&mut builder, &mut annulled, end, span, start, flag);
                close(&mut builder, span, end, flag);
                builder.switch_to_block(spans[opened]);
                span = opened + 1;
                start = end;
                flag = guard_flags[alternate.guard];
                opened += 1;
            }
            finish(&mut builder, &mut annulled, end, span, start, flag);
            close(&mut builder, span, end, flag);
        }
        if !alternates.is_empty() {
            // Every span has closed.
        } else if let Some((block, pass, when)) = header {
            let completed = progress(&mut builder, prior, steps.len() + span, flag);
            let next = builder.ins().iadd_imm_u(pass, 1);
            let room = builder
                .ins()
                .icmp(IntCC::UnsignedLessThan, next, pass_limit);
            let test = if when { IntCC::NotEqual } else { IntCC::Equal };
            let back = builder
                .ins()
                .icmp_imm_u(test, flag.expect("terminal condition"), 0);
            let again = builder.ins().band(room, back);
            builder
                .ins()
                .brif(again, block, &[next.into()], exit, &[completed.into()]);
        } else {
            finish(&mut builder, &mut annulled, steps.len(), span, start, flag);
            let completed = progress(&mut builder, prior, steps.len() + span, flag);
            builder.ins().jump(exit, &[completed.into()]);
        }
        builder.switch_to_block(exit);
        let mut result = builder.ins().uextend(types::I64, retired);
        if let Some((r, c, ..)) = adjust {
            for (variable, shift) in [(r, 32), (c, 48)] {
                let value = builder.use_var(variable);
                let value = builder.ins().band_imm_u(value, 0xffff);
                let value = builder.ins().uextend(types::I64, value);
                let value = builder.ins().ishl_imm_u(value, shift);
                result = builder.ins().bor(result, value);
            }
        }
        builder.ins().return_(&[result]);
        builder.seal_all_blocks();
        builder.finalize(target);
        let (entry, code_bytes) = finish_code(module, id, &mut context)?;
        Ok(Self {
            _allocation: allocation,
            entry,
            code_bytes,
            repeats: repeat.is_some(),
            guard_boundaries,
        })
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    /// Whether the last branch can return directly to the first step.
    pub fn repeats(&self) -> bool {
        self.repeats
    }

    /// Prefix lengths supported by this block, longest first. The caller
    /// decides which can fit before the next observation.
    pub fn guard_boundaries(&self) -> impl Iterator<Item = usize> {
        let mut bits = self.guard_boundaries;
        std::iter::from_fn(move || {
            let n = bits.checked_ilog2()?;
            bits &= !(1 << n);
            Some(n as usize)
        })
    }

    /// Return earlier passes and the completed prefix, excluding a refused
    /// transfer. A guard boundary must be in this block. Refuse an
    /// invalid cut before entering generated code.
    /// The handler receives the tag, the step's position, its address or
    /// argument and its operand. The position counts earlier passes in the
    /// upper half and steps before this one in the lower half.
    /// The handler must return None before any effect if it cannot perform the
    /// access. It runs through the platform C ABI and must not unwind.
    pub fn run<F>(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        hi_lo: [&mut u64; 2],
        limit: BlockLimit,
        memory: F,
    ) -> BlockProgress
    where
        F: FnMut(u32, u32, u64, u64) -> Option<u64>,
    {
        self.run_with_slack(registers, hi_lo, limit, Slack::default(), memory)
    }

    /// Like `run`, letting rejoins spend `slack`. In a block with rejoins
    /// the upper half of a handler's position carries, instead of passes,
    /// the retired words plus clocks that rejoins added before the step,
    /// as a 16-bit two's complement value.
    pub fn run_with_slack<F>(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        [hi, lo]: [&mut u64; 2],
        limit: BlockLimit,
        slack: Slack,
        mut memory: F,
    ) -> BlockProgress
    where
        F: FnMut(u32, u32, u64, u64) -> Option<u64>,
    {
        let control = match limit {
            BlockLimit::Passes(passes) => u32::from(passes),
            BlockLimit::GuardBoundary(n) => {
                if n >= MAX_MAIN || self.guard_boundaries & (1 << n) == 0 {
                    return BlockProgress::default();
                }
                GUARD_BOUNDARY + n as u32
            }
        };
        // SAFETY: The module uses the platform ABI for both Entry and Transfer.
        // It stays alive for the call. GPR offsets are validated. HI and LO
        // are separate exclusive u64 borrows, each accessed at offset zero.
        // transfer_slot is at most FALLBACK for any tag. All loads of
        // Transfer<F> use constant in-bounds pointer-sized offsets into
        // the aligned immutable array for this F. Each handler has the
        // same signature and receives only its matching closure and an
        // initialized, aligned stack scalar as mutable borrows.
        // No borrow escapes and no guest value supplies a host pointer.
        let result = unsafe {
            let entry = std::mem::transmute::<*const u8, Entry<F>>(self.entry);
            entry(
                registers.as_mut_ptr(),
                &mut memory,
                &const { handlers::<F>() },
                control,
                hi,
                lo,
                u64::from(slack.retired) | (u64::from(slack.ticks) << 32),
            )
        };
        BlockProgress {
            prior_passes: (result as u32 >> 16) as u16,
            retired: (result as u32 & (CONDITION - 1)) as usize,
            condition: result as u32 & CONDITION != 0,
            retired_adjust: i32::from((result >> 32) as u16 as i16),
            clock_adjust: i32::from((result >> 48) as u16 as i16),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Binary;
    use Operand::{Immediate, Register};

    #[test]
    fn a_cut_after_a_slot_preserves_its_decision_and_skips_the_next_guard() {
        let guard = Step::Guard {
            condition: Expression::Value(Register(1)),
            exit_when: false,
            allow_prefix: true,
            annul: false,
        };
        let clear = Step::Write {
            output: 1,
            expression: Expression::Value(Immediate(0)),
        };
        let code = CompiledBlock::compile(&[guard, clear, guard, clear, clear]).unwrap();
        assert_eq!(code.guard_boundaries().collect::<Vec<_>>(), [4, 2, 0]);
        for (cut, retired, condition) in [
            (0, 0, false),
            (2, 2, true),
            (4, 4, false),
            // Refuse cuts inside a pair or outside the block.
            (1, 0, false),
            (3, 0, false),
            (5, 0, false),
            (usize::MAX, 0, false),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = 1;
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::GuardBoundary(cut),
                |_, _, _, _| unreachable!(),
            );
            assert_eq!(
                done,
                BlockProgress {
                    prior_passes: 0,
                    retired,
                    condition,
                    ..BlockProgress::default()
                }
            );
            assert_eq!(registers[1], u64::from(retired == 0));
        }
    }

    #[test]
    fn a_rejoin_loops_within_its_slack_and_merges_after_a_diamond() {
        let add = |output, left, right| Step::Write {
            output,
            expression: Expression::Binary(Binary::DoublewordAdd, left, right),
        };
        let set = |output, value| Step::Write {
            output,
            expression: Expression::Value(Immediate(value)),
        };
        // A loop: the guard's other side returns to the first step.
        let looping = [
            add(2, Register(2), Register(1)),
            add(1, Register(1), Immediate(u64::MAX)),
            Step::Guard {
                condition: Expression::Value(Register(1)),
                exit_when: true,
                allow_prefix: false,
                annul: false,
            },
            add(3, Register(3), Immediate(1)),
            set(4, 7),
        ];
        let back = Alternate {
            guard: 2,
            start: 5,
            rejoin: Some(Rejoin {
                target: 0,
                retired: 4,
                clocks: 1,
            }),
        };
        let code = CompiledBlock::compile_region(&looping, &[back]).unwrap();
        for (slack, retired, adjust, r1) in [
            (
                Slack {
                    retired: 100,
                    ticks: 100,
                },
                5,
                8,
                0,
            ),
            // The second edge needs 8 words; only one fits.
            (
                Slack {
                    retired: 4,
                    ticks: 100,
                },
                6,
                4,
                1,
            ),
            // Clocks count against ticks only.
            (
                Slack {
                    retired: 100,
                    ticks: 9,
                },
                6,
                4,
                1,
            ),
            (
                Slack {
                    retired: 100,
                    ticks: 10,
                },
                5,
                8,
                0,
            ),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = 3;
            let done = code.run_with_slack(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                slack,
                |_, _, _, _| unreachable!(),
            );
            assert_eq!(done.retired, retired);
            assert_eq!(done.retired_adjust, adjust);
            assert_eq!(done.clock_adjust, adjust / 4);
            assert_eq!(registers[1], r1);
            assert_eq!(registers[2], [3, 5, 6][(adjust / 4) as usize]);
            assert_eq!(registers[3], 1 + (adjust / 4) as u64);
            assert_eq!(registers[4], if r1 == 0 { 7 } else { 0 });
        }
        // Without slack, as from `run`, the guard's side exits.
        let mut registers = [0; REGISTER_COUNT];
        registers[1] = 3;
        let done = code.run(
            &mut registers,
            [&mut 0, &mut 0],
            BlockLimit::Passes(1),
            |_, _, _, _| None,
        );
        assert_eq!((done.retired, done.retired_adjust), (6, 0));

        // A diamond: either side reaches the merge, then the shared tail.
        let diamond = [
            Step::Guard {
                condition: Expression::Value(Register(1)),
                exit_when: true,
                allow_prefix: false,
                annul: false,
            },
            set(5, 1),
            set(2, 10),
            set(3, 20),
            set(4, 30),
            set(2, 99),
        ];
        let merge = Alternate {
            guard: 0,
            start: 5,
            rejoin: Some(Rejoin {
                target: 3,
                retired: 0,
                clocks: 0,
            }),
        };
        let code = CompiledBlock::compile_region(&diamond, &[merge]).unwrap();
        for side in [0, 1] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = side;
            let done = code.run_with_slack(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                Slack::default(),
                |_, _, _, _| unreachable!(),
            );
            assert_eq!((done.retired, done.retired_adjust), (5, 0));
            assert_eq!(
                registers[2..=5],
                [if side == 0 { 10 } else { 99 }, 20, 30, 1]
            );
        }
        // A rejoin may not arrive at a slot, after one, or beyond the steps.
        for target in [1, 2, 6] {
            let merge = Alternate {
                rejoin: Some(Rejoin {
                    target,
                    retired: 0,
                    clocks: 0,
                }),
                ..merge
            };
            assert!(CompiledBlock::compile_region(&diamond, &[merge]).is_err());
        }
    }

    #[test]
    fn an_annulling_guard_runs_its_slot_only_on_the_side_that_exits() {
        let set = |output, value| Step::Write {
            output,
            expression: Expression::Value(Immediate(value)),
        };
        let steps = [
            Step::Guard {
                condition: Expression::Value(Register(1)),
                exit_when: true,
                allow_prefix: true,
                annul: true,
            },
            Step::Write {
                output: 2,
                expression: Expression::Binary(Binary::DoublewordAdd, Register(2), Immediate(1)),
            },
            set(3, 5),
            set(4, 6),
        ];
        let code = CompiledBlock::compile(&steps).unwrap();
        for (taken, limit, retired, adjust) in [
            (0, BlockLimit::Passes(1), 4, (-1, 1)),
            (1, BlockLimit::Passes(1), 2, (0, 0)),
            // A cut after the slot still discards it on the other side.
            (0, BlockLimit::GuardBoundary(2), 2, (-1, 1)),
            (1, BlockLimit::GuardBoundary(2), 2, (0, 0)),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = taken;
            let done = code.run(&mut registers, [&mut 0, &mut 0], limit, |_, _, _, _| None);
            assert_eq!(done.retired, retired);
            assert_eq!((done.retired_adjust, done.clock_adjust), adjust);
            assert_eq!(done.condition, taken != 0);
            assert_eq!(registers[2], taken);
            assert_eq!(registers[3], if retired == 4 { 5 } else { 0 });
        }
    }

    #[test]
    fn a_guard_that_ends_the_block_reports_its_predicate_after_the_slot() {
        let add = Step::Write {
            output: 2,
            expression: Expression::Binary(Binary::DoublewordAdd, Register(2), Immediate(1)),
        };
        for annul in [false, true] {
            let steps = [
                Step::Guard {
                    condition: Expression::Value(Register(1)),
                    exit_when: true,
                    allow_prefix: true,
                    annul,
                },
                add,
            ];
            let code = CompiledBlock::compile(&steps).unwrap();
            for taken in [0, 1] {
                let mut registers = [0; REGISTER_COUNT];
                registers[1] = taken;
                let done = code.run(
                    &mut registers,
                    [&mut 0, &mut 0],
                    BlockLimit::Passes(1),
                    |_, _, _, _| None,
                );
                let annulled = annul && taken == 0;
                assert_eq!(done.retired, 2);
                assert_eq!(done.condition, taken != 0);
                assert_eq!(
                    (done.retired_adjust, done.clock_adjust),
                    if annulled { (-1, 1) } else { (0, 0) }
                );
                assert_eq!(registers[2], u64::from(!annulled));
            }
        }
    }

    #[test]
    fn a_full_main_span_can_end_in_a_guard_with_a_side() {
        let add = Step::Write {
            output: 2,
            expression: Expression::Binary(Binary::DoublewordAdd, Register(2), Immediate(1)),
        };
        let mut steps = vec![add; MAX_MAIN - 2];
        steps.extend([
            Step::Guard {
                condition: Expression::Value(Register(1)),
                exit_when: true,
                allow_prefix: true,
                annul: false,
            },
            add,
        ]);
        steps.push(add);
        let alternate = Alternate {
            guard: MAX_MAIN - 2,
            start: MAX_MAIN,
            rejoin: None,
        };
        let code = CompiledBlock::compile_region(&steps, &[alternate]).unwrap();
        assert_eq!(code.guard_boundaries().collect::<Vec<_>>(), [MAX_MAIN - 2]);
        for taken in [0, 1] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = taken;
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                |_, _, _, _| None,
            );
            assert_eq!(registers[2], MAX_MAIN as u64 - 1 + taken);
            assert_eq!(done.retired, MAX_MAIN + 2 * taken as usize);
        }
    }

    #[test]
    fn a_trailing_guard_can_loop_through_an_empty_rejoin_until_its_slack_runs_out() {
        // r2 += 1 while r1 != r2: the guard's side rejoins the entry.
        let steps = [
            Step::Write {
                output: 2,
                expression: Expression::Binary(Binary::DoublewordAdd, Register(2), Immediate(1)),
            },
            Step::Guard {
                condition: Expression::Binary(Binary::Equal, Register(1), Register(2)),
                exit_when: false,
                allow_prefix: true,
                annul: false,
            },
            Step::Write {
                output: 3,
                expression: Expression::Binary(Binary::DoublewordAdd, Register(3), Immediate(1)),
            },
        ];
        let alternates = [Alternate {
            guard: 1,
            start: 3,
            rejoin: Some(Rejoin {
                target: 0,
                retired: 3,
                clocks: 0,
            }),
        }];
        let code = CompiledBlock::compile_region(&steps, &alternates).unwrap();
        for (stop, slack, retired_adjust, r2) in [(5, 100, 12, 5), (5, 6, 6, 3)] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = stop;
            let done = code.run_with_slack(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                Slack {
                    retired: slack,
                    ticks: u16::MAX,
                },
                |_, _, _, _| None,
            );
            assert_eq!(done.retired_adjust, retired_adjust);
            assert_eq!(registers[2], r2);
            assert_eq!(registers[3], r2);
        }
    }

    #[test]
    fn a_followed_call_writes_the_link_and_offers_cuts_around_it() {
        let write = |output, value| Step::Write {
            output,
            expression: Expression::Value(Immediate(value)),
        };
        let steps = [
            write(1, 1),
            Step::Link { link: 0x40 },
            write(2, 2),
            write(3, 3),
        ];
        let code = CompiledBlock::compile(&steps).unwrap();
        assert_eq!(code.guard_boundaries().collect::<Vec<_>>(), [3, 1]);
        for (limit, retired) in [
            (BlockLimit::GuardBoundary(1), 1),
            (BlockLimit::GuardBoundary(3), 3),
            (BlockLimit::Passes(1), 4),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            let done = code.run(&mut registers, [&mut 0, &mut 0], limit, |_, _, _, _| None);
            assert_eq!(done.retired, retired);
            assert_eq!(registers[31], if retired > 1 { 0x40 } else { 0 });
            assert_eq!(registers[3], u64::from(retired == 4) * 3);
        }
        // The call needs a non-branch slot and a successor.
        assert!(CompiledBlock::compile(&steps[..3]).is_err());
        // A call at the entry offers no empty cut before it.
        let entry = CompiledBlock::compile(&steps[1..]).unwrap();
        assert_eq!(entry.guard_boundaries().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_guard_side_continues_into_its_alternate_only_in_a_full_run() {
        let write = |output, value| Step::Write {
            output,
            expression: Expression::Value(Immediate(value)),
        };
        let guard = Step::Guard {
            condition: Expression::Value(Register(1)),
            exit_when: false,
            allow_prefix: true,
            annul: false,
        };
        let refused = Step::Store {
            source: Register(0),
            address: Expression::Value(Immediate(0)),
            tag: 0x2b,
        };
        // Main: guard, slot, two words. Alternate: two words, or a
        // refused store first.
        for (first, full_alternate) in [(write(5, 9), 7), (refused, 5)] {
            let steps = [
                guard,
                write(2, 7),
                write(3, 1),
                write(4, 1),
                first,
                write(6, 9),
            ];
            let alternate = Alternate {
                guard: 0,
                start: 4,
                rejoin: None,
            };
            let code = CompiledBlock::compile_region(&steps, &[alternate]).unwrap();
            assert_eq!(code.guard_boundaries().collect::<Vec<_>>(), [2, 0]);
            for (r1, limit, retired) in [
                (1, BlockLimit::Passes(1), 4),
                (0, BlockLimit::Passes(1), full_alternate),
                // Only a full run takes the alternate.
                (0, BlockLimit::Passes(0), 2),
                (0, BlockLimit::GuardBoundary(2), 2),
                (0, BlockLimit::GuardBoundary(0), 0),
            ] {
                let mut registers = [0; REGISTER_COUNT];
                registers[1] = r1;
                let done = code.run(&mut registers, [&mut 0, &mut 0], limit, |_, _, _, _| None);
                assert_eq!(
                    done,
                    BlockProgress {
                        prior_passes: 0,
                        retired,
                        condition: r1 != 0 && retired != 0,
                        ..BlockProgress::default()
                    },
                    "r1 {r1} retired {retired}"
                );
                let alternate_ran = retired > 4;
                assert_eq!(registers[2], if retired >= 2 { 7 } else { 0 });
                assert_eq!(registers[3], u64::from(retired == 4));
                assert_eq!(
                    registers[5],
                    if alternate_ran && retired == 7 { 9 } else { 0 }
                );
                assert_eq!(registers[6], if retired == 7 { 9 } else { 0 });
            }
        }
    }

    #[test]
    fn an_alternate_needs_a_main_guard_and_its_own_words() {
        let write = Step::Write {
            output: 1,
            expression: Expression::Value(Immediate(1)),
        };
        let guard = Step::Guard {
            condition: Expression::Value(Register(1)),
            exit_when: true,
            allow_prefix: false,
            annul: false,
        };
        let steps = [guard, write, write, write, write];
        for alternates in [
            // Not a guard.
            vec![Alternate {
                guard: 1,
                start: 3,
                rejoin: None,
            }],
            // Empty, then repeated.
            vec![Alternate {
                guard: 0,
                start: 5,
                rejoin: None,
            }],
            vec![
                Alternate {
                    guard: 0,
                    start: 3,
                    rejoin: None,
                },
                Alternate {
                    guard: 0,
                    start: 4,
                    rejoin: None,
                },
            ],
        ] {
            assert!(CompiledBlock::compile_region(&steps, &alternates).is_err());
        }
        assert!(
            CompiledBlock::compile_region(
                &steps,
                &[Alternate {
                    guard: 0,
                    start: 3,
                    rejoin: None
                }]
            )
            .is_ok()
        );
    }

    #[test]
    fn transfer_tags_reach_the_current_handler_unchanged() {
        // Cross both ends of the specialized range and include holes in
        // it. All of these are opaque tags at the generated-code boundary.
        for tags in [
            (0x20..=0x3f).collect::<Vec<_>>(),
            vec![0, 0x10, 0x1f, 0x40, 0x41, u32::MAX],
        ] {
            let stores = tags
                .iter()
                .map(|&tag| Step::Store {
                    tag,
                    address: Expression::Value(Register(1)),
                    source: Register(2),
                })
                .collect::<Vec<_>>();
            let code = CompiledBlock::compile(&stores).unwrap();
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = 0xffff_ffff_8000_0100;
            registers[2] = u64::MAX;
            let mut seen = Vec::new();
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                |tag, _, address, value| {
                    seen.push((tag, address, value));
                    Some(0)
                },
            );
            assert_eq!(done.retired, tags.len());
            assert_eq!(seen.len(), tags.len());
            for (i, &tag) in tags.iter().enumerate() {
                assert_eq!(seen[i], (tag, 0xffff_ffff_8000_0100, u64::MAX));
            }

            // Re-enter the same code with another closure and refuse
            // the second transfer. No later callback can run.
            let mut attempts = 0;
            let stopped = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                |_, _, _, _| {
                    attempts += 1;
                    (attempts != 2).then_some(0)
                },
            );
            assert_eq!(attempts, 2);
            assert_eq!(stopped.retired, 1);
        }
    }

    #[test]
    fn handler_predicate_controls_the_slot_without_borrowing_a_register() {
        let test = Step::Test {
            tag: 5,
            likely: Some(false),
        };
        let slot = Step::Load {
            output: 1,
            address: Expression::Value(Register(1)),
            tag: 6,
        };
        let guard = Step::Guard {
            condition: Expression::Value(Register(2)),
            exit_when: true,
            allow_prefix: false,
            annul: false,
        };
        for steps in [&[test][..], &[test, slot, slot], &[guard, test, slot]] {
            assert!(CompiledBlock::compile(steps).is_err());
        }
        let code = CompiledBlock::compile(&[test, slot]).unwrap();
        for (limit, predicate, reply, retired, calls, condition) in [
            (0, Some(0), Some(3), 0, 0, false),
            (1, None, Some(3), 0, 1, false),
            (1, Some(1 << 62), Some(3), 1, 1, true),
            (1, Some(0), None, 1, 2, false),
            (1, Some(0), Some(3), 2, 2, false),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = 7;
            let mut trace = Vec::new();
            let result = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(limit),
                |tag, _, address, value| {
                    trace.push((tag, address, value));
                    if tag == 5 { predicate } else { reply }
                },
            );
            assert_eq!(trace, [(5, 0, 0), (6, 7, 0)][..calls]);
            assert_eq!(result.retired, retired);
            assert_eq!(result.condition, condition);
            assert_eq!(registers[1], if retired == 2 { 3 } else { 7 });
        }
    }

    #[test]
    fn a_direct_call_replaces_the_guard_decision_and_forwards_its_link() {
        let link = 0xffff_ffff_8000_0120;
        let call = Step::Call { link };
        let guard = Step::Guard {
            condition: Expression::Value(Register(1)),
            exit_when: true,
            allow_prefix: false,
            annul: false,
        };
        let slot = Step::Load {
            output: 31,
            address: Expression::Value(Register(31)),
            tag: 1,
        };
        for steps in [&[call][..], &[call, slot, slot], &[guard, call, slot]] {
            assert!(CompiledBlock::compile(steps).is_err());
        }
        let nop = Step::Write {
            output: 0,
            expression: Expression::Value(Immediate(0)),
        };
        let code = CompiledBlock::compile(&[guard, nop, call, slot]).unwrap();
        for (taken, limit, reply, retired, expected) in [
            (true, 1, None, 2, 7),
            (false, 0, None, 2, 7),
            (false, 1, None, 3, link),
            (false, 1, Some(9), 4, 9),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = u64::from(taken);
            registers[31] = 7;
            let mut address = None;
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(limit),
                |_, _, value, _| {
                    address = Some(value);
                    reply
                },
            );
            assert_eq!(done.retired, retired);
            assert_eq!(done.condition, taken || retired > 2);
            assert_eq!(address, (retired > 2).then_some(link));
            assert_eq!(registers[31], expected);
        }
    }

    #[test]
    fn sample_the_full_predicate_before_the_slot_and_keep_it_across_refusal() {
        let branch = Step::Branch {
            condition: Expression::Value(Register(3)),
            repeat_when: None,
        };
        let slot = Step::Load {
            output: 3,
            address: Expression::Value(Register(2)),
            tag: 9,
        };
        for steps in [&[branch][..], &[branch, branch], &[branch, slot, slot]] {
            assert!(CompiledBlock::compile(steps).is_err());
        }
        let code = CompiledBlock::compile(&[branch, slot]).unwrap();
        for predicate in [0, 1 << 62] {
            for (active, reply, retired) in [(false, None, 0), (true, None, 1), (true, Some(1), 2)]
            {
                let mut registers = [0; REGISTER_COUNT];
                registers[2] = 42;
                registers[3] = predicate;
                let mut calls = Vec::new();
                let done = code.run(
                    &mut registers,
                    [&mut 0, &mut 0],
                    BlockLimit::Passes(u16::from(active)),
                    |tag, _, address, _| {
                        calls.push((tag, address));
                        reply
                    },
                );
                let expected = if active { &[(9, 42)][..] } else { &[] };
                assert_eq!(calls, expected);
                assert_eq!(
                    done,
                    BlockProgress {
                        prior_passes: 0,
                        retired,
                        condition: active && predicate != 0,
                        ..BlockProgress::default()
                    }
                );
                assert_eq!(registers[3], reply.unwrap_or(predicate));
            }
        }
    }

    #[test]
    fn repeat_uses_the_pre_slot_predicate_and_stops_at_the_pass_limit() {
        let code = CompiledBlock::compile(&[
            Step::Write {
                output: 1,
                expression: Expression::Binary(Binary::DoublewordAdd, Register(1), Immediate(1)),
            },
            Step::Branch {
                condition: Expression::Value(Register(2)),
                repeat_when: Some(true),
            },
            Step::Write {
                output: 2,
                expression: Expression::Value(Register(3)),
            },
        ])
        .unwrap();
        // Clearing the predicate in the first slot still allows pass two.
        // With the predicate held high the pass count must never wrap.
        for (limit, slot, count, prefix, condition) in [
            (0, 0, 1, 1, false),
            (1, 0, 1, 3, true),
            (10, 0, 2, 3, false),
            (u16::MAX, 1, 65535, 3, true),
        ] {
            let mut registers = [0; REGISTER_COUNT];
            registers[2] = 1;
            registers[3] = slot;
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(limit),
                |_, _, _, _| None,
            );
            assert_eq!(registers[1], count);
            assert_eq!(registers[2], if limit == 0 { 1 } else { slot });
            assert_eq!(u64::from(done.prior_passes), count - 1);
            assert_eq!(done.retired, prefix);
            assert_eq!(done.condition, condition);
        }
    }

    #[test]
    fn overflow_between_stores_keeps_only_the_first_store_and_the_original_operand() {
        use CheckedArithmetic::*;
        let store = |tag| Step::Store {
            source: Register(1),
            address: Expression::Value(Immediate(0)),
            tag,
        };
        for (operation, left) in [
            (WordAdd, 0x5555_5555_7fff_ffff),
            (WordSubtract, 0x8000_0000),
            (DoublewordAdd, i64::MAX as u64),
            (DoublewordSubtract, i64::MIN as u64),
        ] {
            let code = CompiledBlock::compile(&[
                store(1),
                Step::Checked {
                    output: 1,
                    operation,
                    left: Register(1),
                    right: Immediate(1),
                },
                store(2),
            ])
            .unwrap();
            let mut registers = [0; REGISTER_COUNT];
            registers[1] = left;
            let mut stores = Vec::new();
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                |tag, _, _, value| {
                    stores.push((tag, value));
                    Some(0)
                },
            );
            assert_eq!(done.retired, 1);
            assert_eq!(stores, [(1, left)]);
            assert_eq!(registers[1], left);
        }
    }

    #[test]
    fn merge_uses_the_incoming_destination_then_the_backedge_value() {
        let block = CompiledBlock::compile(&[
            Step::MergeLoad {
                output: 31,
                address: Expression::Value(Immediate(3)),
                tag: 1,
            },
            Step::Branch {
                condition: Expression::Value(Register(4)),
                repeat_when: Some(true),
            },
            Step::Write {
                output: 4,
                expression: Expression::Value(Register(0)),
            },
        ])
        .unwrap();
        let mut registers = [0; REGISTER_COUNT];
        registers[4] = 1;
        registers[31] = 0x1234;
        let mut operands = Vec::new();
        let progress = block.run(
            &mut registers,
            [&mut 0, &mut 0],
            BlockLimit::Passes(3),
            |_, _, _, old| {
                operands.push(old);
                Some((old << 8) | 0xab)
            },
        );
        assert_eq!(operands, [0x1234, 0x0012_34ab]);
        assert_eq!(registers[31], 0x1234_abab);
        assert_eq!(progress.prior_passes, 1);
        assert_eq!(progress.retired, 3);
        assert!(!progress.condition);
    }

    #[test]
    fn each_transfer_learns_its_pass_and_step() {
        // Fixed-tag handlers (0x23, 0x2b) and the generic one (9) see the
        // same position encoding as the returned progress.
        let block = CompiledBlock::compile(&[
            Step::Write {
                output: 4,
                expression: Expression::Binary(Binary::WordAdd, Register(4), Immediate(u64::MAX)),
            },
            Step::Load {
                output: 5,
                address: Expression::Value(Immediate(0)),
                tag: 0x23,
            },
            Step::Branch {
                condition: Expression::Value(Register(4)),
                repeat_when: Some(true),
            },
            Step::Store {
                source: Register(5),
                address: Expression::Value(Immediate(0)),
                tag: 0x2b,
            },
        ])
        .unwrap();
        let slot = Step::Effect {
            argument: Expression::Value(Immediate(0)),
            tag: 9,
        };
        let generic = CompiledBlock::compile(&[slot, slot]).unwrap();
        let mut registers = [0; REGISTER_COUNT];
        registers[4] = 3;
        let mut seen = Vec::new();
        let progress = block.run(
            &mut registers,
            [&mut 0, &mut 0],
            BlockLimit::Passes(3),
            |tag, position, _, _| {
                seen.push((tag, position));
                Some(0)
            },
        );
        let pass = |n: u32| n << 16;
        assert_eq!(
            seen,
            [
                (0x23, 1),
                (0x2b, 3),
                (0x23, pass(1) | 1),
                (0x2b, pass(1) | 3),
                (0x23, pass(2) | 1),
                (0x2b, pass(2) | 3),
            ]
        );
        assert_eq!((progress.prior_passes, progress.retired), (2, 4));
        seen.clear();
        generic.run(
            &mut registers,
            [&mut 0, &mut 0],
            BlockLimit::Passes(1),
            |tag, position, _, _| {
                seen.push((tag, position));
                Some(0)
            },
        );
        assert_eq!(seen, [(9, 0), (9, 1)]);
    }

    #[test]
    fn transfer_refusal_publishes_only_the_completed_prefix() {
        let code = CompiledBlock::compile(&[
            Step::Load {
                output: 31,
                address: Expression::Binary(
                    Binary::DoublewordAdd,
                    Register(31),
                    Immediate(u64::MAX),
                ),
                tag: 1,
            },
            Step::Write {
                output: 2,
                expression: Expression::Binary(Binary::WordAdd, Register(31), Immediate(1)),
            },
            Step::Store {
                source: Register(2),
                address: Expression::Value(Register(31)),
                tag: 2,
            },
            Step::Load {
                output: 0,
                address: Expression::Value(Register(0)),
                tag: 3,
            },
            Step::Write {
                output: 31,
                expression: Expression::Value(Register(0)),
            },
        ])
        .unwrap();
        for stop in [1, 2, 3, 4] {
            let mut registers = [0; REGISTER_COUNT];
            let mut calls = Vec::new();
            let done = code.run(
                &mut registers,
                [&mut 0, &mut 0],
                BlockLimit::Passes(1),
                |tag, _, address, value| {
                    calls.push((tag, address, value));
                    (tag < stop).then_some(0x7fff_ffff)
                },
            );
            let stored = 0xffff_ffff_8000_0000;
            let expected = [(1, u64::MAX, 0), (2, 0x7fff_ffff, stored), (3, 0, 0)];
            assert_eq!(calls, expected[..(stop as usize).min(3)]);
            assert_eq!(done.retired, [0, 2, 3, 5][stop as usize - 1]);
            assert!(!done.condition);
            assert_eq!(registers[0], 0);
            assert_eq!(registers[2], if stop == 1 { 0 } else { stored });
            assert_eq!(
                registers[31],
                if matches!(stop, 2 | 3) {
                    0x7fff_ffff
                } else {
                    0
                }
            );
        }
    }

    #[test]
    fn a_guard_needs_a_valid_predicate_and_one_plain_slot() {
        let guard = |r| Step::Guard {
            condition: Expression::Value(Register(r)),
            exit_when: true,
            allow_prefix: false,
            annul: false,
        };
        let branch = Step::Branch {
            condition: Expression::Value(Register(2)),
            repeat_when: None,
        };
        let copy = Step::Write {
            output: 1,
            expression: Expression::Value(Register(2)),
        };
        let likely = Step::Likely {
            condition: Expression::Value(Register(1)),
            take_when: false,
        };
        for steps in [
            &[likely][..],
            &[likely, copy, copy],
            &[guard(1), likely, copy],
            &[guard(1)],
            &[guard(1), guard(2), copy, copy],
            &[guard(1), branch, copy],
            &[guard(REGISTER_COUNT), copy, copy],
        ] {
            assert!(CompiledBlock::compile(steps).is_err());
        }
    }

    #[test]
    fn validate_all_register_references_before_emitting_a_block() {
        let invalid = REGISTER_COUNT;
        let address = Expression::Value(Immediate(1));
        let checked = |output, left, right| Step::Checked {
            output,
            operation: CheckedArithmetic::WordAdd,
            left: Register(left),
            right: Register(right),
        };
        for step in [
            checked(invalid, 1, 2),
            checked(1, invalid, 2),
            checked(1, 2, invalid),
            Step::MultiplyWord {
                left: Register(invalid),
                right: Immediate(1),
                signed: true,
            },
            Step::MultiplyWord {
                left: Immediate(1),
                right: Register(invalid),
                signed: false,
            },
            Step::ReadHi { output: invalid },
            Step::ReadLo { output: invalid },
            Step::Write {
                output: invalid,
                expression: address,
            },
            Step::MergeLoad {
                output: invalid,
                address,
                tag: 0,
            },
            Step::MergeLoad {
                output: 1,
                address: Expression::Value(Register(invalid)),
                tag: 0,
            },
            Step::Load {
                output: invalid,
                address,
                tag: 0,
            },
            Step::Load {
                output: 1,
                address: Expression::Value(Register(invalid)),
                tag: 0,
            },
            Step::Effect {
                argument: Expression::Value(Register(invalid)),
                tag: 0,
            },
            Step::Store {
                source: Register(invalid),
                address,
                tag: 0,
            },
        ] {
            assert!(CompiledBlock::compile(&[step]).is_err());
        }
    }
}
