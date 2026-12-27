// SPDX-License-Identifier: GPL-3.0-or-later

//! Hot prefixes ending before an unhandled effect or after a branch slot.

mod floating;

use std::ops::Range;

use super::{
    Action, Binary, Compilation, DelaySlot, Expression, HiLoOperation, IntegerOp, Machine,
    NativeCpu, NativeCpuStats, Operand, OperatingMode, Producer, RunRequest, VirtualAddress,
    cpu_stall, lower_expression, lower_operand,
};
use crate::{
    Access, GuestTime, PhysicalAddress,
    cop0::Cop0,
    cop1::{Cop1Arithmetic, Cop1Condition, Cop1MemoryOp},
    dcache::DataCache,
    hidden_rdram::Rdram,
    integer_ir::CheckedArithmetic,
    reference::LineTiming,
    ri::{self, RdramMap},
};
use pinch64_native::block::{
    Alternate, BlockLimit, BlockProgress, CheckedArithmetic as NativeChecked, CompiledBlock,
    MAX_ALTERNATES, MAX_MAIN, MAX_STEPS, Rejoin, Slack, Step,
};

// Per-engine host budgets. Profiling recurring dispatch PCs favored waiting
// for thousands of visits over compiling many short-lived prefixes.
// A miss or an exhausted budget always leaves stepping available.
const SLOTS: usize = 8192;
pub(super) const HOT: u16 = 4096;
const MAX_BLOCKS: usize = 256;
const MAX_EMPTY_ENTRIES: u8 = 8;
const RETRY_INTERVAL: u8 = 64;
const MIN_WORDS: usize = 6;
// Use the full native block capacity. Splitting long hot paths earlier
// can leave the rest of the basic block to ordinary execution.
const MAX_WORDS: usize = 32;
// Words in one alternate span, the other side of a main-path guard.
const MAX_ALTERNATE_WORDS: usize = 16;
// Joins along the main path: followed branches, calls and the returns
// that match them.
const MAX_JOINS: usize = 6;

#[derive(Default)]
pub(super) struct Cache {
    sites: Vec<Site>,
    // Each attempt costs one slot. Failed plans keep their charges.
    // Discarded blocks are a subset of charges, released only under
    // pressure so that changing code cannot force immediate retries.
    charges: usize,
    invalidated: usize,
    hand: usize,
    denied: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum History {
    Cold,
    Warm,
    AwaitingRetry,
}

#[derive(Default)]
struct Site {
    pc: u64,
    hits: u16,
    misses: u8,
    pause: u8,
    recently_used: bool,
    // With spare capacity, only inspect indices where a resident
    // actually prevented another PC from warming.
    contended: bool,
    // The eviction sweep clears recently_used. Keep restart eligibility
    // separate so a sweep cannot erase useful work on this timeline.
    productive: bool,
    retained: bool,
    block: Option<Box<Block>>,
}

#[derive(Clone, Copy)]
enum Target {
    Direct(VirtualAddress),
    LinkRegister,
}

#[derive(Clone, Copy)]
struct Branch {
    // Exit position when the branch still owes its slot. Positions in
    // alternate span `n` are word indices plus `n`.
    slot: usize,
    span: u8,
    target: Target,
    // Jumps have no predicate. In particular, a call inside a block
    // must ignore any flag left over from an earlier guard.
    take_when: Option<bool>,
    likely: bool,
}

impl Branch {
    fn taken(self, condition: bool) -> bool {
        self.take_when.is_none_or(|value| value == condition)
    }
}

// Indexed by exit position: retired words on the main path, and in an
// alternate span also one more per span before it. Position 0 is an
// empty prefix after a backedge.
// Each possible exit knows its paid interlocks, the producer that may
// still interlock its successor, and any current branch decision.
#[derive(Clone, Copy, Default)]
struct Exit {
    // Words retired on this exit's path, which can differ from its
    // position in an alternate span.
    retired: u8,
    // Byte offset of the sequential PC after the last retired word,
    // before applying a possible branch decision. Zero on an empty pass.
    next: i32,
    clocks: u32,
    // Reserve the worst case at entry. Charge the actual waits at exit.
    max_ticks: u32,
    // Even a transfer with no wait still needs CU1.
    needs_cop1: bool,
    producer: Option<Producer>,
    branch: Option<Branch>,
}

// A branch, a direct call or a return to a followed call joins the next
// piece of the main path after its slot. A callee can precede its caller
// in guest memory.
#[derive(Clone, Copy)]
struct TakenPath {
    prefix: usize,
    target: VirtualAddress,
}

// The other side of a main-path guard, entered by generated code.
#[derive(Clone, Copy)]
struct Span {
    guard: usize,
    // Index of its first word in `Block::words`.
    start: usize,
    origin: VirtualAddress,
    // Continue on the main path after the span's last word.
    rejoin: Option<Rejoin>,
}

struct Block {
    // In order of their prefixes.
    joins: Box<[TakenPath]>,
    // Main-path words. Alternate spans follow them in `words`.
    main: usize,
    alternates: Box<[Span]>,
    // The most words and worst-case ticks of any exit position.
    // Rejoins can add to them within the slack of a run.
    longest: u32,
    duration: u32,
    rejoins: bool,
    // Annulling guards, each adjusting the counts once per pass.
    annuls: u16,
    cop1: floating::Operations,
    writes_status: bool,
    words: Box<[u32]>,
    // KSEG0 words, whose translation no TLB write can change.
    direct: bool,
    checked: Option<crate::icache::InstructionView>,
    exits: Box<[Exit]>,
    // Charged only when another pass actually retires its first word.
    backedge_wait: u32,
    // Fill clocks per pass that the last run spent or lacked. Later runs
    // of a repeating block leave that much room in each pass.
    fill_clocks: u32,
    code: CompiledBlock,
}

impl Cache {
    pub(super) fn has_charges(&self) -> bool {
        self.charges != 0
    }

    pub(super) fn for_restart(mut self) -> Self {
        let mut charges = 0;
        for site in &mut self.sites {
            if site.productive {
                // Move only the PC and the owned code. No borrowed machine
                // state survives a call. A retained block takes one ordinary
                // slot and gets no second chance until it retires work again.
                *site = Site {
                    pc: site.pc,
                    block: site.block.take(),
                    retained: true,
                    ..Site::default()
                };
                charges += 1;
            } else {
                *site = Site::default();
            }
        }
        Self {
            sites: self.sites,
            charges,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn exhaust_compilation_budget(&mut self) -> usize {
        std::mem::replace(&mut self.charges, MAX_BLOCKS)
    }

    #[cold]
    fn reclaim_one(&mut self, index: usize) {
        let full = self.charges == MAX_BLOCKS;
        // Spend a discarded block's charge before evicting a resident.
        if full && self.invalidated != 0 {
            // If a different PC also blocks this index, count this
            // inspection as its chance. Further hits renew it.
            let site = &mut self.sites[index];
            site.contended = false;
            site.recently_used = false;
            self.invalidated -= 1;
            self.charges -= 1;
            return;
        }
        // One lap at most. Inspect competing indices in turn, since
        // the final denial can always belong to the same hot resident.
        for _ in 0..SLOTS {
            let site = &mut self.sites[self.hand];
            self.hand = (self.hand + 1) % SLOTS;
            if site.block.is_none() || (!full && !site.contended) {
                continue;
            }
            site.contended = false;
            // Only work that retired earns another chance.
            if std::mem::take(&mut site.recently_used) {
                continue;
            }
            // Between calls with exclusive access to the engine. No
            // generated code or other site retains a link to this block.
            *site = Site::default();
            self.charges -= 1;
            break;
        }
    }

    fn index(pc: VirtualAddress) -> usize {
        let hash = (pc.0 >> 2) ^ (pc.0 >> 15);
        hash as usize % SLOTS
    }

    // Consult the successor's own history without recording a visit.
    // After crossing HOT without a block, hits spaces out retries. It
    // no longer measures warmup and cannot rank two competing paths.
    fn history(&self, pc: VirtualAddress) -> History {
        let Some(site) = self.sites.get(Self::index(pc)).filter(|s| s.pc == pc.0) else {
            return History::Cold;
        };
        if site.block.is_some() {
            History::Warm
        } else if site.hits >= HOT {
            History::AwaitingRetry
        } else if site.hits >= HOT / 2 {
            History::Warm
        } else {
            History::Cold
        }
    }

    fn site(&mut self, pc: VirtualAddress, compilation_stopped: bool) -> Option<usize> {
        self.visit(pc, compilation_stopped, true)
    }

    // A miss is final. For a live block or the threshold visit, leave
    // everything unchanged until dispatch can attempt the entry.
    fn visit(
        &mut self,
        pc: VirtualAddress,
        compilation_stopped: bool,
        dispatch: bool,
    ) -> Option<usize> {
        if self.sites.is_empty() {
            if compilation_stopped {
                return None;
            }
            self.sites.resize_with(SLOTS, Site::default);
        }
        let index = Self::index(pc);
        if self.sites[index].pc == pc.0 && self.sites[index].block.is_some() {
            let site = &mut self.sites[index];
            if site.pause != 0 {
                site.pause -= 1;
                return None;
            }
            return Some(index);
        }
        if compilation_stopped {
            return None;
        }
        let full = self.charges == MAX_BLOCKS;
        if full || self.sites[index].block.is_some() {
            if !full {
                self.sites[index].contended = true;
            }
            // One shared counter for both limits. Return at most one
            // slot per cycle, even when several working sets compete.
            self.denied = self.denied.wrapping_add(1);
            if self.denied == 0 {
                self.reclaim_one(index);
            }
            return None;
        }
        let site = &mut self.sites[index];
        if site.pc != pc.0 {
            // During warmup let each alias cancel one visit instead
            // of erasing the whole count. Never transfer the count to
            // a different PC or protect a failed discovery this way.
            if (1..HOT).contains(&site.hits) {
                site.hits -= 1;
                return None;
            }
            *site = Site {
                pc: pc.0,
                ..Site::default()
            };
        }
        // Unsupported or temporarily unavailable sites get another
        // discovery attempt after a full counter cycle.
        let hits = site.hits.wrapping_add(1);
        if dispatch || hits != HOT {
            site.hits = hits;
        }
        (hits == HOT).then_some(index)
    }
}

impl NativeCpu {
    pub(in crate::reference) fn record_block_miss(&mut self, pc: VirtualAddress) -> bool {
        self.blocks
            .visit(pc, !self.compilation.enabled(), false)
            .is_none()
    }
}

fn decode(
    word: u32,
    op: IntegerOp,
    // Exit position before the word, and the position a COP1 result
    // must have reached for this word to consume it.
    index: usize,
    follows: usize,
    cop1: &mut floating::Operations,
    count_register: &mut Option<usize>,
) -> Option<(Step, Option<Producer>)> {
    let address = |base, displacement: i16| {
        lower_expression(Expression::Binary(
            Binary::DoublewordAdd,
            base,
            Operand::Constant(i64::from(displacement) as u64),
        ))
    };
    let tag = word >> 26;
    Some(match op.0 {
        Action::HiLo {
            operation: HiLoOperation::MultiplyWord { signed },
            left,
            right,
            ..
        } => (
            Step::MultiplyWord {
                left: lower_operand(left),
                right: lower_operand(right),
                signed,
            },
            Some(Producer::WordProduct),
        ),
        Action::HiLo {
            operation: HiLoOperation::ReadHi,
            destination: output,
            ..
        } => (Step::ReadHi { output }, None),
        Action::HiLo {
            operation: HiLoOperation::ReadLo,
            destination: output,
            ..
        } => (Step::ReadLo { output }, None),
        Action::MoveCop0 { gpr, transfer }
            if transfer.write && !transfer.doubleword && transfer.register == 12 =>
        {
            (
                Step::Effect {
                    argument: lower_expression(Expression::Value(Operand::Register(gpr))),
                    tag: WRITE_STATUS,
                },
                Some(Producer::Cop0Write),
            )
        }
        Action::MoveCop0 { gpr, transfer } if !transfer.write && !transfer.doubleword => {
            match transfer.register {
                // Count samples the entry tick. Status reads see
                // prior successful writes, including on a repeated pass.
                9 if index == 0 => *count_register = Some(gpr),
                12 => {}
                _ => return None,
            }
            let register = Operand::Constant(u64::from(transfer.register));
            (
                Step::Load {
                    output: gpr,
                    address: lower_expression(Expression::Value(register)),
                    tag,
                },
                (gpr != 0).then_some(Producer::Cop0(gpr)),
            )
        }
        // Discovery and every entry require kernel mode, where the
        // doubleword move forms are also available.
        Action::Cop1Transfer(transfer) => (cop1.transfer(transfer), None),
        Action::Cop1Binary(op) => (
            cop1.arithmetic(index, follows, word, Cop1Arithmetic::Binary(op)),
            None,
        ),
        Action::Cop1Unary(op) => (
            cop1.arithmetic(index, follows, word, Cop1Arithmetic::Unary(op)),
            None,
        ),
        Action::Cop1Condition(Cop1Condition::Compare(op)) => (
            cop1.arithmetic(index, follows, word, Cop1Arithmetic::Compare(op)),
            None,
        ),
        Action::Cop1Memory {
            operation,
            register,
            base,
            displacement,
        } => {
            let producer = match operation {
                Cop1MemoryOp::LoadWord => Some(Producer::Lwc1(register)),
                Cop1MemoryOp::LoadDoubleword => None,
                Cop1MemoryOp::StoreWord | Cop1MemoryOp::StoreDoubleword => {
                    Some(Producer::CachedStore)
                }
            };
            let call = floating::Call::Memory(operation, register);
            (cop1.push(call, address(base, displacement)), producer)
        }
        Action::Write { output, expression } => (
            Step::Write {
                output,
                expression: lower_expression(expression),
            },
            None,
        ),
        Action::CheckedArithmetic {
            output,
            operation,
            left,
            right,
        } => (
            Step::Checked {
                output,
                operation: match operation {
                    CheckedArithmetic::WordAdd => NativeChecked::WordAdd,
                    CheckedArithmetic::WordSubtract => NativeChecked::WordSubtract,
                    CheckedArithmetic::DoublewordAdd => NativeChecked::DoublewordAdd,
                    CheckedArithmetic::DoublewordSubtract => NativeChecked::DoublewordSubtract,
                },
                left: lower_operand(left),
                right: lower_operand(right),
            },
            None,
        ),
        Action::Merge {
            register,
            base,
            displacement,
            transfer,
        } if transfer.access == crate::Access::Load && transfer.width == 4 => (
            Step::MergeLoad {
                output: register,
                address: address(base, displacement),
                tag,
            },
            (register != 0).then_some(Producer::Load(register)),
        ),
        Action::Load {
            output,
            base,
            displacement,
            ..
        } => (
            Step::Load {
                output,
                address: address(base, displacement),
                tag,
            },
            (output != 0).then_some(Producer::Load(output)),
        ),
        Action::Store {
            source,
            base,
            displacement,
            ..
        } => (
            Step::Store {
                source: lower_operand(source),
                address: address(base, displacement),
                tag,
            },
            Some(Producer::CachedStore),
        ),
        _ => return None,
    })
}

/// The 32-bit TLB-mapped segments that kernel code reaches: the user
/// segment, and KSSEG with KSEG3 (sign-extended `0xc000_0000` up). The
/// live translation is checked at every entry. The kernel segments' last
/// page is left out, so that the PC after any word of a block, and after
/// its delay slot, stays below the top of the address space.
const USER: Range<u64> = 0..0x8000_0000;
const KERNEL_MAPPED: Range<u64> = 0xffff_ffff_c000_0000..0xffff_ffff_ffff_f000;

fn is_mapped_code(pc: VirtualAddress) -> bool {
    USER.contains(&pc.0) || KERNEL_MAPPED.contains(&pc.0)
}

/// Whether `pc` and `dest` lie in one segment, so that the words between
/// them use the same kind of instruction check and their offset fits 32
/// bits. Discovery reads no word outside the entry PC's segment, so no
/// path wraps from one end of the address space to the other.
fn same_segment(pc: VirtualAddress, dest: VirtualAddress) -> bool {
    if pc.is_kseg0() {
        dest.is_kseg0()
    } else if USER.contains(&pc.0) {
        USER.contains(&dest.0)
    } else {
        KERNEL_MAPPED.contains(&pc.0) && KERNEL_MAPPED.contains(&dest.0)
    }
}

// An independently useful prefix needs an immediate backedge. Two
// shorter pieces can earn a block together if the tail contains only
// register writes around the backedge. The normal decoder still checks
// every word and decides whether repeated passes are possible.
fn branches_back(
    machine: &Machine,
    target: VirtualAddress,
    pc: VirtualAddress,
    prefix: usize,
) -> bool {
    let read = |at| {
        let word = machine.cached_kernel_instruction(VirtualAddress(at))?;
        IntegerOp::lower(word, machine.cop0.as_ref()).map(|op| op.0)
    };
    let short = prefix < MIN_WORDS;
    // Stop before the tail could meet the admission floor on its own.
    for writes in 0..MIN_WORDS - 2 {
        let at = target.0 + 4 * writes as u64;
        match read(at) {
            Some(Action::Write { .. }) if short => continue,
            Some(Action::Branch {
                displacement,
                likely: false,
                link: false,
                ..
            }) => {
                return (at + 4).wrapping_add_signed(4 * i64::from(displacement)) == pc.0
                    && (!short
                        || (prefix + writes + 2 >= MIN_WORDS
                            && matches!(read(at + 4), Some(Action::Write { .. }))));
            }
            _ => return false,
        }
    }
    false
}

// The main-path index of the first visit to `at` among the first `len`
// words, in the pieces that start at `pc` and at each join.
fn main_index(
    pc: VirtualAddress,
    joins: &[TakenPath],
    len: usize,
    at: VirtualAddress,
) -> Option<usize> {
    let starts = std::iter::once((0, pc)).chain(joins.iter().map(|p| (p.prefix, p.target)));
    let ends = joins.iter().map(|p| p.prefix).chain([len]);
    starts.zip(ends).find_map(|((start, origin), end)| {
        let bytes = at.0.checked_sub(origin.0)?;
        let index = start + usize::try_from(bytes / 4).ok()?;
        (bytes.is_multiple_of(4) && index < end.min(len)).then_some(index)
    })
}

// The terminal branch for a guard that has no successor.
fn ending(step: Step) -> Option<Step> {
    let Step::Guard {
        condition,
        exit_when,
        annul,
        ..
    } = step
    else {
        return None;
    };
    Some(if annul {
        Step::Likely {
            condition,
            take_when: exit_when,
        }
    } else {
        Step::Branch {
            condition,
            repeat_when: None,
        }
    })
}

// The exit position before word `index`: each alternate adds one exit,
// before its first word.
fn position(alternates: &[Span], index: usize) -> usize {
    index + alternates.iter().filter(|span| span.start <= index).count()
}

// The first planned word at `at`: on the main path, or in an alternate,
// the current one ending at `len`.
fn planned(
    pc: VirtualAddress,
    joins: &[TakenPath],
    main: usize,
    alternates: &[Span],
    len: usize,
    at: VirtualAddress,
) -> Option<usize> {
    main_index(pc, joins, main, at).or_else(|| {
        alternates.iter().enumerate().find_map(|(n, span)| {
            let end = alternates.get(n + 1).map_or(len, |next| next.start);
            let bytes = at.0.checked_sub(span.origin.0)?;
            let index = span.start + usize::try_from(bytes / 4).ok()?;
            (bytes.is_multiple_of(4) && index < end).then_some(index)
        })
    })
}

fn discover(
    machine: &Machine,
    compilation: &mut Compilation,
    stats: &mut NativeCpuStats,
    cache: &mut Cache,
) -> Option<Box<Block>> {
    let block = discover_with(machine, compilation, stats, cache, true)?;
    // COP1 timing and Count samples key on static positions. Plan such a
    // block again without rejoins before anything is compiled.
    match block {
        Plan::Ready(block) => Some(block),
        Plan::WithoutRejoins => match discover_with(machine, compilation, stats, cache, false)? {
            Plan::Ready(block) => Some(block),
            Plan::WithoutRejoins => None,
        },
    }
}

enum Plan {
    Ready(Box<Block>),
    WithoutRejoins,
}

fn discover_with(
    machine: &Machine,
    compilation: &mut Compilation,
    stats: &mut NativeCpuStats,
    cache: &mut Cache,
    rejoins: bool,
) -> Option<Plan> {
    let cop0 = machine.cop0.as_ref()?;
    let pc = machine.cpu.pc;
    let mut words = Vec::new();
    let mut steps = Vec::new();
    let mut exits = vec![Exit::default()];
    let mut clocks = 0;
    let mut cop1 = floating::Operations::default();
    let mut previous: Option<Producer> = None;
    let mut count_register = None;
    let mut joins: Vec<TakenPath> = Vec::new();
    // Return addresses of the calls followed so far, innermost last.
    let mut links: Vec<u64> = Vec::new();
    // Guards whose other side can continue in an alternate span.
    let mut sides: Vec<(usize, VirtualAddress)> = Vec::new();
    let mut alternates: Vec<Span> = Vec::new();
    let mut main = 0;
    // Words before the current span that its path did not retire.
    let mut skip = 0;
    let mut limit = if rejoins { MAX_MAIN } else { MAX_WORDS };
    // Plans without rejoins keep the earlier capacity and shape.
    let (max_steps, max_alternates, max_words, max_alternate_words, max_joins) = if rejoins {
        (
            MAX_STEPS,
            MAX_ALTERNATES,
            MAX_MAIN,
            2 * MAX_ALTERNATE_WORDS,
            2 * MAX_JOINS,
        )
    } else {
        (64, 4, MAX_WORDS, MAX_ALTERNATE_WORDS, MAX_JOINS)
    };
    'spans: loop {
        while words.len() < limit {
            let i = words.len();
            let span = alternates.len();
            let at = match (alternates.last(), joins.last()) {
                (Some(alternate), _) => {
                    VirtualAddress(alternate.origin.0 + (i - alternate.start) as u64 * 4)
                }
                (None, Some(path)) => VirtualAddress(path.target.0 + (i - path.prefix) as u64 * 4),
                (None, None) => VirtualAddress(pc.0 + i as u64 * 4),
            };
            // An alternate that arrives at a word already planned
            // continues there.
            // A guard needs its successor in its own span.
            let after_guard = alternates.last().is_some_and(|current| {
                steps.len() >= current.start + 2
                    && matches!(steps[steps.len() - 2], Step::Guard { .. })
            });
            if span > 0
                && rejoins
                && !after_guard
                && let Some(target) = planned(pc, &joins, main, &alternates, words.len(), at)
                && let Some(rejoin) = rejoin_at(&exits, &words, &alternates, target, previous)
            {
                alternates.last_mut().expect("current span").rejoin = Some(rejoin);
                break;
            }
            if !same_segment(pc, at) {
                break;
            }
            let Some(word) = machine.cached_kernel_instruction(at) else {
                break;
            };
            // Every word lies in the entry PC's segment, so its offset, even
            // in a backward call, and the sequential PC after it fit a signed
            // byte offset.
            let offset = at.0 as i32 - pc.0 as i32;
            let Some(op) = IntegerOp::lower(word, Some(cop0)) else {
                break;
            };
            #[derive(Clone, Copy)]
            enum Predicate {
                Integer(Expression),
                Cop1,
            }
            let branch = |predicate, displacement: i16, take_when_true, likely| {
                let pc = (at.0 + 4).wrapping_add_signed(i64::from(displacement) * 4);
                Some((
                    Target::Direct(VirtualAddress(pc)),
                    take_when_true,
                    Some((predicate, displacement, likely)),
                ))
            };
            let control = match op.0 {
                Action::Branch {
                    condition,
                    take_when_true,
                    likely,
                    link: false,
                    displacement,
                } => branch(
                    Predicate::Integer(condition),
                    displacement,
                    take_when_true,
                    likely,
                ),
                Action::Cop1Condition(Cop1Condition::Branch {
                    take_when_true,
                    likely,
                    displacement,
                }) => branch(Predicate::Cop1, displacement, take_when_true, likely),
                Action::DirectJump { index, link: true } => Some((
                    Target::Direct(crate::integer_ir::direct_jump_target(at, index)),
                    true,
                    None,
                )),
                Action::RegisterJump {
                    source: Operand::Register(31),
                    link: None,
                } => Some((Target::LinkRegister, true, None)),
                _ => None,
            };
            if let Some((target, take_when_true, decision)) = control {
                // Require a resident, supported slot before sampling the
                // decision, even when an untaken branch would annul it.
                if i + 2 <= limit
                && let Some(slot) = machine.cached_kernel_instruction(VirtualAddress(at.0 + 4))
                && let Some(slot_op) = IntegerOp::lower(slot, Some(cop0))
                // The live link after the slot must still be the one JR sampled.
                && (!matches!(target, Target::LinkRegister) || match slot_op.0 {
                    Action::Write { output, .. }
                    | Action::CheckedArithmetic { output, .. }
                    | Action::Load { output, .. } => output != 31,
                    Action::Store { .. } => true,
                    _ => false,
                })
                && let Some((step, producer)) = decode(slot, slot_op, i + 1 + span, i + 1 + span, &mut cop1, &mut count_register)
                {
                    let branch = Some(Branch {
                        slot: i + 1 + span,
                        span: span as u8,
                        likely: decision.is_some_and(|(_, _, likely)| likely),
                        target,
                        take_when: decision.map(|_| take_when_true),
                    });
                    clocks += previous.map_or(0, |p| p.internal_wait(word));
                    let needs_cop1 =
                        cop1.required() || matches!(decision, Some((Predicate::Cop1, ..)));
                    let max_ticks = (i - skip) as u32 + clocks + cop1.max_wait;
                    words.extend([word, slot]);
                    exits.extend([
                        Exit {
                            retired: (i - skip + 1) as u8,
                            next: offset + 4,
                            clocks,
                            max_ticks: max_ticks + 1,
                            needs_cop1,
                            producer: None,
                            branch,
                        },
                        Exit {
                            retired: (i - skip + 2) as u8,
                            next: offset + 8,
                            clocks,
                            max_ticks: max_ticks + 2,
                            needs_cop1,
                            producer,
                            branch,
                        },
                    ]);
                    let Some((condition, displacement, likely)) = decision else {
                        let joinable = span == 0 && joins.len() < max_joins;
                        match target {
                            // Follow the fixed callee in the same instruction
                            // view, and remember where it returns.
                            Target::Direct(dest) if joinable && same_segment(pc, dest) => {
                                let link = at.0.wrapping_add(8);
                                steps.extend([Step::Call { link }, step]);
                                links.push(link);
                                joins.push(TakenPath {
                                    prefix: words.len(),
                                    target: dest,
                                });
                                previous = producer;
                                continue;
                            }
                            // A return to the innermost followed call
                            // continues in the caller while the live link
                            // still names it. Otherwise it leaves through
                            // the live link like any return.
                            Target::LinkRegister
                                if joinable
                                    && let Some(&link) = links.last()
                                    && same_segment(pc, VirtualAddress(link)) =>
                            {
                                links.pop();
                                steps.extend([
                                    Step::Guard {
                                        condition: lower_expression(Expression::Binary(
                                            Binary::Equal,
                                            Operand::Register(31),
                                            Operand::Constant(link),
                                        )),
                                        exit_when: false,
                                        allow_prefix: words.len() >= MIN_WORDS,
                                        annul: false,
                                    },
                                    step,
                                ]);
                                joins.push(TakenPath {
                                    prefix: words.len(),
                                    target: VirtualAddress(link),
                                });
                                previous = producer;
                                continue;
                            }
                            Target::Direct(_) => {
                                steps.extend([
                                    Step::Call {
                                        link: at.0.wrapping_add(8),
                                    },
                                    step,
                                ]);
                            }
                            Target::LinkRegister => {
                                steps.extend([
                                    Step::Branch {
                                        condition: lower_expression(Expression::Value(
                                            Operand::Constant(1),
                                        )),
                                        repeat_when: None,
                                    },
                                    step,
                                ]);
                            }
                        }
                        break;
                    };
                    let Predicate::Integer(condition) = condition else {
                        steps.extend([cop1.branch(likely.then_some(take_when_true)), step]);
                        break;
                    };
                    // Visits from other edges cannot make an unreachable
                    // successor useful here.
                    let known_taken = match condition {
                        Expression::Value(Operand::Constant(v)) => Some((v != 0) == take_when_true),
                        _ => None,
                    };
                    let condition = lower_expression(condition);
                    // With rejoins a likely branch continues on its
                    // annulling side. The taken side, after the slot, can
                    // become an alternate.
                    // The main path skips a producing slot only where
                    // its next word would not wait for that result.
                    let skips_producer = producer.is_none_or(|p| {
                        machine
                            .cached_kernel_instruction(VirtualAddress(at.0 + 8))
                            .is_some_and(|next| p.internal_wait(next) == 0)
                    });
                    if likely
                        && rejoins
                        && known_taken.is_none()
                        && skips_producer
                        && let Target::Direct(dest) = target
                        && same_segment(pc, dest)
                        && (span == 0 || alternates.len() + sides.len() < max_alternates)
                    {
                        sides.push((steps.len(), dest));
                        steps.extend([
                            Step::Guard {
                                condition,
                                exit_when: take_when_true,
                                allow_prefix: span == 0 && words.len() >= MIN_WORDS,
                                annul: true,
                            },
                            step,
                        ]);
                        previous = producer;
                        continue;
                    }
                    if likely {
                        steps.extend([
                            Step::Likely {
                                condition,
                                take_when: take_when_true,
                            },
                            step,
                        ]);
                        break;
                    }
                    if rejoins
                        && span > 0
                        && let Target::Direct(dest) = target
                        && same_segment(pc, dest)
                    {
                        // An alternate jumps back to a planned word.
                        if known_taken == Some(true)
                            && let Some(at) =
                                planned(pc, &joins, main, &alternates, words.len(), dest)
                            && let Some(rejoin) =
                                rejoin_at(&exits, &words, &alternates, at, producer)
                        {
                            // The jump has no predicate to sample.
                            let n = exits.len();
                            for exit in &mut exits[n - 2..] {
                                if let Some(branch) = &mut exit.branch {
                                    branch.take_when = None;
                                }
                            }
                            steps.extend([
                                Step::Write {
                                    output: 0,
                                    expression: lower_expression(Expression::Value(
                                        Operand::Constant(0),
                                    )),
                                },
                                step,
                            ]);
                            alternates.last_mut().expect("current span").rejoin = Some(rejoin);
                            break;
                        }
                        // Continue on the fallthrough. The taken side can
                        // become another alternate.
                        if known_taken.is_none() && alternates.len() + sides.len() < max_alternates
                        {
                            sides.push((steps.len(), dest));
                            steps.extend([
                                Step::Guard {
                                    condition,
                                    exit_when: take_when_true,
                                    allow_prefix: false,
                                    annul: false,
                                },
                                step,
                            ]);
                            previous = producer;
                            continue;
                        }
                    }
                    // A backward branch into this path loops inside the
                    // block: continue past it, and let its taken side
                    // return to the earlier word. A branch to the entry
                    // keeps repeating the whole block instead.
                    if rejoins
                        && span == 0
                        && known_taken.is_none()
                        && let Target::Direct(dest) = target
                        && dest != pc
                        && same_segment(pc, dest)
                        && let Some(target) = main_index(pc, &joins, words.len() - 2, dest)
                        && rejoin_at(&exits, &words, &alternates, target, producer).is_some()
                    {
                        sides.push((steps.len(), dest));
                        steps.extend([
                            Step::Guard {
                                condition,
                                exit_when: take_when_true,
                                allow_prefix: words.len() >= MIN_WORDS,
                                annul: false,
                            },
                            step,
                        ]);
                        previous = producer;
                        continue;
                    }
                    if displacement > 1
                        && span == 0
                        && words.len() < max_words
                        && let Target::Direct(dest) = target
                    {
                        use History::{AwaitingRetry, Cold, Warm};
                        let short = words.len() < MIN_WORDS;
                        let fallthrough = cache.history(VirtualAddress(at.0 + 8));
                        // A tail too short to compile alone can already be
                        // awaiting retry. Only reconsider it opposite a cold
                        // fallthrough. Keep the live predicate in every case.
                        let follow = joins.len() < max_joins
                            && same_segment(pc, dest)
                            && match (known_taken, fallthrough, cache.history(dest)) {
                                (Some(false), ..) | (None, Warm, _) => false,
                                (Some(true), ..) | (None, _, Warm) => {
                                    short || branches_back(machine, dest, pc, words.len())
                                }
                                (None, Cold, AwaitingRetry) if short => {
                                    branches_back(machine, dest, pc, words.len())
                                }
                                _ => false,
                            };
                        if follow || (known_taken != Some(true) && (short || fallthrough == Warm)) {
                            if follow {
                                joins.push(TakenPath {
                                    prefix: words.len(),
                                    target: dest,
                                });
                            }
                            let other = if follow {
                                VirtualAddress(at.0 + 8)
                            } else {
                                dest
                            };
                            if known_taken.is_none() && same_segment(pc, other) {
                                sides.push((steps.len(), other));
                            }
                            steps.extend([
                                Step::Guard {
                                    condition,
                                    exit_when: take_when_true != follow,
                                    allow_prefix: !short,
                                    annul: false,
                                },
                                step,
                            ]);
                            previous = producer;
                            continue;
                        }
                    }
                    // With rejoins the main path continues through any
                    // other direct branch: on the fallthrough, with the
                    // taken side as an alternate, or along a jump.
                    if rejoins
                        && span == 0
                        && words.len() < max_words
                        && let Target::Direct(dest) = target
                        && dest != pc
                        && same_segment(pc, dest)
                        && (known_taken != Some(true) || joins.len() < max_joins)
                    {
                        let follow = known_taken == Some(true);
                        if follow {
                            joins.push(TakenPath {
                                prefix: words.len(),
                                target: dest,
                            });
                        } else if known_taken.is_none() {
                            sides.push((steps.len(), dest));
                        }
                        steps.extend([
                            Step::Guard {
                                condition,
                                exit_when: take_when_true != follow,
                                allow_prefix: words.len() >= MIN_WORDS,
                                annul: false,
                            },
                            step,
                        ]);
                        previous = producer;
                        continue;
                    }
                    // Resampling Count requires a fixed distance between issues.
                    // A non-COP1 slot can leave a wait before the next pass.
                    let repeat_when = (span == 0
                        && matches!(target, Target::Direct(dest) if dest == pc)
                        && (count_register.is_none() || cop1.max_wait == 0)
                        && !floating::is_call(step))
                    .then_some(take_when_true);
                    steps.extend([
                        Step::Branch {
                            condition,
                            repeat_when,
                        },
                        step,
                    ]);
                }
                break;
            }
            // An alternate's first word follows its guard's slot.
            let follows = match alternates.last() {
                Some(alternate) if alternate.start == i => {
                    position(&alternates, alternate.guard) + 2
                }
                _ => i + span,
            };
            let Some((step, producer)) =
                decode(word, op, i + span, follows, &mut cop1, &mut count_register)
            else {
                break;
            };
            clocks += previous.map_or(0, |p| p.internal_wait(word));
            words.push(word);
            steps.push(step);
            exits.push(Exit {
                retired: (words.len() - skip) as u8,
                next: offset + 4,
                clocks,
                max_ticks: (words.len() - skip) as u32 + clocks + cop1.max_wait,
                needs_cop1: cop1.required(),
                producer,
                branch: None,
            });
            previous = producer;
        }
        if alternates.is_empty() {
            joins.retain(|p| p.prefix < words.len());
            for path in &joins {
                if let Step::Call { link } = steps[path.prefix - 2] {
                    // The call's exits already name the target. Inside the
                    // block only the link write remains, visible even to a
                    // refused slot.
                    steps[path.prefix - 2] = Step::Link { link };
                }
            }
            // Short leaves can still retire the entire body and return in
            // one entry. Keep the usual floor for other prefixes and calls.
            let minimum = match exits.last()?.branch {
                Some(Branch {
                    target: Target::LinkRegister,
                    ..
                }) => 4,
                _ => MIN_WORDS,
            };
            if words.len() < minimum {
                return None;
            }
            // An interlocked consumer can leave a second, later Count value
            // pending in the source register. Only take that pair when the ALU
            // overwrites it. Keep other pairs on the ordinary writeback path.
            if let Some(reg) = count_register
                && cpu_stall::GprRead::Count.interlocks(words[1], reg)
                && !matches!(steps[1], Step::Write { output, .. } if output == reg)
            {
                return None;
            }
            main = words.len();
            // A repeating block keeps its loop. A guard that became the
            // final branch has no other side left.
            if let [
                ..,
                Step::Branch {
                    repeat_when: Some(_),
                    ..
                },
                _,
            ] = steps.as_slice()
            {
                sides.clear();
            }
            sides.retain(|&(guard, _)| {
                (guard + 2 < main || (rejoins && guard + 2 == main))
                    && matches!(steps[guard], Step::Guard { .. })
            });
            sides.truncate(max_alternates);
            // A warm successor can be absent or unsupported in the current
            // instruction view. Without a successor the guard ends the
            // block, unless its side loops back to the planned path.
            if !sides.iter().any(|&(guard, _)| guard + 2 == main)
                && let [.., step, _] = steps.as_mut_slice()
                && let Some(last) = ending(*step)
            {
                *step = last;
            }
            sides.reverse();
        } else if let Some(span) = alternates.last()
            && let [.., step, _] = &mut steps[span.start..]
            && let Some(last) = ending(*step)
        {
            // A guard at the end of an alternate has no successor there.
            *step = last;
            let guard = steps.len() - 2;
            sides.retain(|&(g, _)| g != guard);
        } else if let Some(span) = alternates.last()
            && words.len() == span.start
            && span.rejoin.is_none()
        {
            // Nothing on this side compiled. Its guard still exits, and
            // one that ends the main path becomes its final branch.
            let guard = alternates.pop().expect("current span").guard;
            exits.pop();
            if guard + 2 == main
                && let Some(last) = ending(steps[guard])
            {
                steps[guard] = last;
            }
        }
        // Continue on the next guard's other side, after its slot.
        let Some((guard, other)) = sides.pop() else {
            break 'spans;
        };
        if words.len() + 2 > max_steps {
            break 'spans;
        }
        let after_slot = exits[position(&alternates, guard) + 2];
        alternates.push(Span {
            guard,
            start: words.len(),
            origin: other,
            rejoin: None,
        });
        exits.push(after_slot);
        skip = words.len() - usize::from(after_slot.retired);
        clocks = after_slot.clocks;
        previous = after_slot.producer;
        limit = max_steps.min(words.len() + max_alternate_words);
    }
    // A loop guard that ended the main path but got no alternate, as
    // when earlier sides filled the steps, ends the block as a branch.
    if main >= 2
        && !alternates.iter().any(|span| span.guard + 2 == main)
        && let Some(last) = ending(steps[main - 2])
    {
        steps[main - 2] = last;
    }
    let rejoined = alternates.iter().any(|span| span.rejoin.is_some());
    if rejoined && (cop1.required() || count_register.is_some()) {
        return Some(Plan::WithoutRejoins);
    }
    let code = compilation.attempt(stats, || {
        let alternates: Vec<_> = alternates
            .iter()
            .map(|span| Alternate {
                guard: span.guard,
                start: span.start,
                rejoin: span.rejoin,
            })
            .collect();
        CompiledBlock::compile_region(&steps, &alternates)
    });
    // Failed plans still consume budget while retries are possible.
    // A stopped compiler cannot retry. Leave a cold engine able to
    // skip native dispatch after a publication failure.
    if compilation.enabled() {
        cache.charges += 1;
    }
    let Some(code) = code else {
        stats.compile_failure += 1;
        return None;
    };
    stats.compiled_bytes += code.code_bytes() as u64;
    let backedge_wait = exits[main]
        .producer
        .map_or(0, |p| p.internal_wait(words[0]));
    Some(Plan::Ready(Box::new(Block {
        rejoins: rejoined,
        annuls: steps
            .iter()
            .filter(|step| matches!(step, Step::Guard { annul: true, .. }))
            .count() as u16,
        joins: joins.into(),
        main,
        alternates: alternates.into(),
        longest: exits.iter().map(|e| u32::from(e.retired)).max()?,
        duration: exits.iter().map(|e| e.max_ticks).max()?,
        cop1,
        backedge_wait,
        fill_clocks: 0,
        writes_status: exits
            .iter()
            .any(|exit| matches!(exit.producer, Some(Producer::Cop0Write))),
        words: words.into(),
        direct: pc.is_kseg0(),
        checked: None,
        exits: exits.into(),
        code,
    })))
}

// An edge to main-path word `target` from a route whose last exit is the
// last of `exits` and whose last word leaves `producer`. The target's
// exit describes the main route there: its next word, producer and no
// pending branch must also hold on this route. Only counts differ.
fn rejoin_at(
    exits: &[Exit],
    words: &[u32],
    alternates: &[Span],
    target: usize,
    producer: Option<Producer>,
) -> Option<Rejoin> {
    let route = exits.last()?;
    let main = exits.get(position(alternates, target))?;
    // The target word, and an exit before it, see the planned producer.
    // Another one may arrive only where neither makes that word wait. An
    // exit hands a store's wait to stepping, which drops it for an
    // uncached or refused transfer, so equal nonzero waits are not enough.
    let word = *words.get(target)?;
    let wait = |p: Option<Producer>| p.map_or(0, |p| p.internal_wait(word));
    let same = main.producer == producer || (wait(main.producer) == 0 && wait(producer) == 0);
    (main.branch.is_none() && same).then(|| Rejoin {
        target,
        retired: i32::from(route.retired) - i32::from(main.retired),
        clocks: route.clocks as i32 - main.clocks as i32,
    })
}

// Six-bit opcodes identify transfers. Distinguish a Status write
// from MFC0 without encoding a register number in a guest value.
const WRITE_STATUS: u32 = 64;

struct Memory<'a> {
    cop0: &'a mut Cop0,
    rcp_interrupt: bool,
    time: GuestTime,
    pass_ticks: u64,
    cache: &'a mut DataCache,
    stats: &'a mut NativeCpuStats,
    ram: usize,
    fill: Option<Fill<'a>>,
}

#[cfg(test)]
thread_local! {
    static REFUSE_FILLS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make this test thread's blocks refuse misses, as before they filled
/// lines, for tests about what a refused transfer leaves behind.
#[cfg(test)]
pub(super) fn refuse_fills() {
    REFUSE_FILLS.set(true);
}

fn fills_refused() -> bool {
    #[cfg(test)]
    return REFUSE_FILLS.get();
    #[cfg(not(test))]
    false
}

/// A miss fills its line under the preconditions of a resident fill
/// and owes the clocks that stepping would charge. The schedule fixes
/// each word's issue tick, apart from earlier fills and COP1 waits in
/// this run, which are counted as they happen.
struct Fill<'a> {
    block: &'a Block,
    pc: VirtualAddress,
    ram: Rdram<'a>,
    layout: RdramMap,
    rdp: Option<&'a mut crate::dp::Dpc>,
    // None when untimed: the line changes, but no clocks are owed.
    timing: Option<LineTiming<'a>>,
    // Stepping times an access from the tick before its word retires.
    // That is the entry tick for the first word. The stride separates
    // the first words of consecutive passes.
    entry: u64,
    stride: u64,
    // Runs catch up VI scanout reads only at their end. Stepping applies
    // them to the RDRAM row history when they fall due, so a timed fill
    // must issue before the first one.
    video_read: u64,
    // Clocks the run may spend beyond its reservation, and those spent.
    spare: u64,
    used: u64,
    // Whether a fill refused for lack of spare clocks.
    short: bool,
    cop1_waits: u64,
    // The latest fill's position and clocks. If that word retires last,
    // its clocks stay owed to the next issue, as after stepping.
    last: Option<(u32, u32)>,
}

impl Fill<'_> {
    // The clocks a fill at `position` leaves owed after the run.
    fn owed(&self, progress: &BlockProgress) -> u32 {
        let block = self.block;
        if block.rejoins {
            // Positions carry the adjustments made before their word.
            // The last word retired after the final rejoin, or it ended a
            // span whose rejoin reached a word that then refused.
            let adjust = progress.retired_adjust + progress.clock_adjust;
            let at =
                |position: usize, adjust: i32| (u32::from(adjust as u16) << 16) | position as u32;
            let n = progress.retired;
            let main_route = (n > 0).then(|| at(block.path_end(n) - 1, adjust));
            let rejoined = block.alternates.iter().enumerate().filter_map(|(k, span)| {
                let rejoin = span
                    .rejoin
                    .filter(|r| position(&block.alternates, r.target) == n)?;
                let end = block
                    .alternates
                    .get(k + 1)
                    .map_or(block.words.len(), |s| s.start)
                    + k
                    + 1;
                Some(at(
                    block.path_end(end) - 1,
                    adjust - rejoin.retired - rejoin.clocks,
                ))
            });
            return self
                .last
                .filter(|&(position, _)| {
                    main_route == Some(position) || rejoined.clone().any(|p| p == position)
                })
                .map_or(0, |(_, clocks)| clocks);
        }
        let full = block.main as u32;
        let prior = u32::from(progress.prior_passes);
        let last = match progress.retired {
            0 if prior == 0 => return 0,
            0 => ((prior - 1) << 16) | (full - 1),
            n => (prior << 16) | (self.block.path_end(n) as u32 - 1),
        };
        self.last
            .filter(|&(position, _)| position == last)
            .map_or(0, |(_, clocks)| clocks)
    }
}

impl Memory<'_> {
    // Called synchronously by generated code. Until all checks pass,
    // leave data, cache state and transfer counters untouched. In
    // particular, a miss must take the ordinary fill and visibility path.
    // Inline into the fixed-tag callback so the data guard and transfer
    // below use the same constant opcode.
    #[inline(always)]
    fn access(&mut self, opcode: u32, position: u32, raw: u64, value: u64) -> Option<u64> {
        if opcode == WRITE_STATUS {
            return self
                .cop0
                .try_write_interrupt_enable(raw, self.rcp_interrupt)
                .then_some(0);
        }
        if opcode == 0x10 {
            let value = self.cop0.read_word(raw as u32, self.time, false)?;
            // Only the first instruction can read Count. Advance
            // the local sample for a possible next full pass.
            if raw == 9 {
                // A final slot's wait can extend past the last guest
                // clock. Only the unused next sample can saturate.
                self.time =
                    GuestTime::from_ticks(self.time.ticks().saturating_add(self.pass_ticks));
            }
            return Some(super::super::sign_extend_word(value));
        }
        let address = VirtualAddress(raw);
        let (access, alignment) = cpu_stall::data_transfer(opcode)?;
        if !raw.is_multiple_of(alignment) {
            return None;
        }
        // Cached KSEG0 while Config K0 says so, which entry checks only for
        // KSEG0 code, or a valid cached TLB mapping for the current ASID.
        // A store also needs the Dirty bit. Any fault or uncached access
        // leaves the access to stepping.
        let physical = Machine::cached_kernel_physical(self.cop0, address, access)?;
        if physical.0 as usize >= self.ram || self.cop0.watch_matches(physical, access) {
            return None;
        }
        // Only these transfers are served below. Decide before a fill,
        // so that any other refuses with no effect.
        if !matches!(
            opcode,
            0x20..=0x29 | 0x2b | 0x31 | 0x35 | 0x37 | 0x39 | 0x3d | 0x3f
        ) {
            return None;
        }
        if self.cache.hit(address, physical).is_none() {
            self.fill(opcode, access, position, address, physical)?;
        }
        let line = self.cache.hit_mut(address, physical)?;
        let stats = &mut self.stats;
        let result = match opcode {
            0x20 | 0x24 => {
                stats.byte_reads += 1;
                let [byte] = line.read(physical);
                if opcode == 0x20 {
                    byte as i8 as i64 as u64
                } else {
                    u64::from(byte)
                }
            }
            0x21 | 0x25 => {
                stats.halfword_reads += 1;
                let half = u16::from_be_bytes(line.read(physical));
                if opcode == 0x21 {
                    half as i16 as i64 as u64
                } else {
                    u64::from(half)
                }
            }
            0x22 | 0x26 => {
                stats.reads += 1;
                Machine::cached_merge_word(line, physical, opcode == 0x22, value)
            }
            0x23 | 0x27 | 0x31 => {
                stats.reads += 1;
                let word = u32::from_be_bytes(line.read(physical));
                if opcode == 0x23 {
                    word as i32 as i64 as u64
                } else {
                    u64::from(word)
                }
            }
            0x35 | 0x37 => {
                stats.doubleword_reads += 1;
                u64::from_be_bytes(line.read(physical))
            }
            0x28 | 0x29 | 0x2b | 0x39 | 0x3d | 0x3f => {
                let width = match opcode {
                    0x28 => {
                        stats.byte_writes += 1;
                        1
                    }
                    0x29 => {
                        stats.halfword_writes += 1;
                        2
                    }
                    0x3d | 0x3f => {
                        stats.doubleword_writes += 1;
                        8
                    }
                    _ => {
                        stats.writes += 1;
                        4
                    }
                };
                line.write(physical, &value.to_be_bytes()[8 - width..]);
                0
            }
            _ => unreachable!("transfer checked before the line"),
        };
        Some(result)
    }

    /// Fill the line for a miss at `position`, or refuse with no effect
    /// where stepping would look beyond this block's words: the Accu64
    /// IRB1 refill before a store, and a dirty victim that overlaps the
    /// successor's instruction line.
    #[cold]
    #[inline(never)]
    fn fill(
        &mut self,
        opcode: u32,
        access: Access,
        position: u32,
        address: VirtualAddress,
        physical: PhysicalAddress,
    ) -> Option<()> {
        let fill = self.fill.as_mut()?;
        let block = fill.block;
        let index = (position & 0xffff) as usize;
        let line = PhysicalAddress(physical.0 & !(crate::dcache::LINE_BYTES as u32 - 1));
        let victim = self.cache.victim(address, physical);
        // Stepping would stop to publish RDP output that the line or the
        // victim's writeback could observe or change.
        if ri::in_register_aperture(line)
            || victim.is_some_and(|v| v.0 as usize >= fill.ram.data.len())
            || Machine::data_fill_awaits_rdp(fill.rdp.as_deref(), fill.layout, line, victim)
        {
            return None;
        }
        if fill.used + u64::from(cpu_stall::MAX_DATA_LINE_STALL) > fill.spare {
            fill.short = true;
            return None;
        }
        let now = if fill.timing.is_some() {
            // Only the next word on the same path is known here. A slot's
            // successor depends on its branch, and the last word's on the exit.
            let next = block.successor(index);
            let next_word = next.map(|n| block.words[n]);
            if opcode == 0x23 && next_word.is_none_or(|word| word >> 26 == 0x2b) {
                return None;
            }
            if opcode == 0x2b
                && block.direct
                && address.is_kseg0()
                && let Some(victim) = victim
            {
                let written = victim.0 / crate::icache::LINE_BYTES as u32;
                let overlaps = next.is_none_or(|n| {
                    block
                        .pc_at(fill.pc, n)
                        .direct_physical(true)
                        .is_none_or(|p| p.0 / crate::icache::LINE_BYTES as u32 == written)
                });
                if overlaps {
                    return None;
                }
            }
            // Passes, or in a block with rejoins the words and clocks
            // that they added before this one.
            let upper = position >> 16;
            let earlier = if block.rejoins {
                i64::from(upper as u16 as i16)
            } else {
                i64::from(upper) * fill.stride as i64
            };
            let now = fill
                .entry
                .checked_add_signed(earlier)
                .expect("a rejoin adds to the schedule")
                + u64::from(block.exits[index].retired)
                + u64::from(block.exits[index + 1].clocks)
                + fill.used
                + fill.cop1_waits;
            if now >= fill.video_read {
                return None;
            }
            now
        } else {
            0
        };
        let result = self
            .cache
            .line(address, physical, &mut fill.ram, fill.layout, None)?;
        // Identity RDRAM answers every line and victim in RAM.
        debug_assert!(!result.unanswered);
        let stall = fill.timing.as_mut().map_or(0, |timing| {
            let rdp = fill.rdp.as_deref_mut();
            timing.stall(result.service, physical, access, now, false, rdp)
        });
        fill.used += u64::from(stall);
        fill.last = Some((position, stall));
        // A later pass samples Count after these clocks.
        self.time = GuestTime::from_ticks(self.time.ticks() + u64::from(stall));
        self.stats.data_fills += 1;
        Some(())
    }
}

impl Block {
    // The guest PC of the word at `index` on this block's path.
    fn pc_at(&self, pc: VirtualAddress, index: usize) -> VirtualAddress {
        if let Some(span) = self.alternates.iter().rev().find(|s| s.start <= index) {
            return VirtualAddress(span.origin.0 + (index - span.start) as u64 * 4);
        }
        match self.joins.iter().rev().find(|path| index >= path.prefix) {
            Some(path) => VirtualAddress(path.target.0 + (index - path.prefix) as u64 * 4),
            None => VirtualAddress(pc.0 + index as u64 * 4),
        }
    }

    // The main path's pieces: their first word index and address.
    fn pieces(&self, pc: VirtualAddress) -> impl Iterator<Item = (usize, VirtualAddress)> + '_ {
        std::iter::once((0, pc)).chain(self.joins.iter().map(|path| (path.prefix, path.target)))
    }

    // The index in `words` of the word at exit `position`. An alternate's
    // positions follow one extra exit per span, before its first word.
    fn word_index(&self, position: usize) -> usize {
        let before = self
            .alternates
            .iter()
            .enumerate()
            .filter(|&(n, span)| span.start + n < position)
            .count();
        position - before
    }

    // The position reached by the last word retired at exit `position`.
    // The exit before an alternate's first word ends its guard's slot.
    fn path_end(&self, position: usize) -> usize {
        self.alternates
            .iter()
            .enumerate()
            .find(|&(n, span)| span.start + n + 1 == position)
            .map_or(position, |(_, span)| {
                self::position(&self.alternates, span.guard) + 2
            })
    }

    // The word that always issues after the one at `position`: none after
    // a branch slot or the last word of a span, whose successors depend
    // on the exit.
    fn successor(&self, position: usize) -> Option<usize> {
        let slot = self.exits[position + 1]
            .branch
            .is_some_and(|branch| branch.slot == position);
        let word = self.word_index(position);
        let end = if word < self.main {
            self.main
        } else {
            self.alternates
                .iter()
                .map(|span| span.start)
                .find(|&start| start > word)
                .unwrap_or(self.words.len())
        };
        (!slot && word + 1 < end).then_some(word + 1)
    }

    // Count only words on the selected path. A stop in the skipped
    // interval is reached only after leaving the generated path.
    fn words_before(&self, pc: VirtualAddress, stop: VirtualAddress) -> u64 {
        let ends = self
            .joins
            .iter()
            .map(|path| Some(path.prefix))
            .chain([None]);
        // In overlapping pieces, the first visit wins. The last piece
        // continues past the block.
        for ((start, at), end) in self.pieces(pc).zip(ends) {
            if let Some(n) = stop.0.checked_sub(at.0).map(|n| n / 4)
                && end.is_none_or(|end| n < (end - start) as u64)
            {
                return start as u64 + n;
            }
        }
        u64::MAX
    }

    fn read_words(&self, machine: &Machine, pc: VirtualAddress, live: &mut [u32]) -> Option<()> {
        let (live, sides) = live.split_at_mut(live.len().min(self.main));
        let mut rest = sides;
        for (i, span) in self.alternates.iter().enumerate() {
            let end = self
                .alternates
                .get(i + 1)
                .map_or(self.words.len(), |s| s.start);
            let (words, more) = rest.split_at_mut((end - span.start).min(rest.len()));
            machine.cached_kernel_words(span.origin, words)?;
            rest = more;
        }
        let mut rest = live;
        let mut pieces = self.pieces(pc).peekable();
        while let Some((start, at)) = pieces.next() {
            let end = pieces.peek().map_or(usize::MAX, |&(next, _)| next);
            let (words, more) = rest.split_at_mut((end - start).min(rest.len()));
            machine.cached_kernel_words(at, words)?;
            rest = more;
        }
        Some(())
    }

    // A full block cannot run. Choose the longest legal prefix without
    // separating the saved branch decision from its common slot.
    #[cold]
    fn prefix(
        &self,
        available: u64,
        ticks: u64,
        cop1_disabled: bool,
    ) -> Option<(usize, BlockLimit)> {
        let fits = |n: usize| n as u64 <= available && u64::from(self.exits[n].max_ticks) <= ticks;
        let full = self.main;
        // Only a final branch stops before its slot. A loop's guard there
        // keeps its side, so it has no decision prefix.
        let looping = self.alternates.iter().any(|span| span.guard + 2 == full);
        if !cop1_disabled && !looping && self.exits[full].branch.is_some() && fits(full - 2) {
            return Some((full - 2, BlockLimit::Passes(0)));
        }
        let n = self
            .code
            .guard_boundaries()
            .find(|&n| (!cop1_disabled || !self.exits[n].needs_cop1) && fits(n))?;
        Some((n, BlockLimit::GuardBoundary(n)))
    }
}

impl Machine {
    pub(in crate::reference) fn run_native_block(
        &mut self,
        request: &RunRequest,
        retired: u64,
        engine: &mut NativeCpu,
    ) -> Option<(u64, Option<DelaySlot>)> {
        let pc = self.cpu.pc;
        let index = engine.blocks.site(pc, !engine.compilation.enabled())?;
        let stats = &mut engine.stats;
        let Some(ticks) = self.native_tick_limit(request) else {
            stats.observation_boundary += 1;
            return None;
        };
        if self.mi_repeat_active() || self.mi_upper_active() || self.devices.is_some() {
            stats.observation_boundary += 1;
            return None;
        }
        let cop0 = self.cop0.as_ref()?;
        // Mapped code needs no extra entry check here: every entry below
        // reads its words again through the live TLB translation.
        if !(pc.is_kseg0() || is_mapped_code(pc))
            || !pc.0.is_multiple_of(4)
            || self.cpu_stall.is_some_and(|s| s.invalidated_fetch)
            || cop0.address_mode().0 != OperatingMode::Kernel
            || (pc.is_kseg0() && !cop0.cached_kseg0())
        {
            stats.instruction_view += 1;
            return None;
        }
        let cache = &mut engine.blocks;
        if cache.sites[index].block.is_none() {
            cache.sites[index].block = discover(self, &mut engine.compilation, stats, cache);
            return None;
        }
        let site = &mut cache.sites[index];
        let block = site.block.as_mut()?;
        let cop1_disabled = block.cop1.required() && !cop0.cop1_usable();
        let full = block.main;
        let room = request.instruction_budget - retired;
        let available = match request.stop_at {
            Some(stop) => room.min(block.words_before(pc, stop)),
            None => room,
        };
        let duration = u64::from(block.duration);
        // A stop can lie on an alternate. Only the main path counts it.
        let whole = block.alternates.is_empty() || request.stop_at.is_none();
        let (count, limit, pass_ticks, reserved) = if whole
            && !cop1_disabled
            && u64::from(block.longest) <= available
            && duration <= ticks
        {
            // Each repeat visits the same guarded words. A stop beyond
            // them cannot limit the number of passes. Register effects
            // and checked D-cache hits leave the instruction view intact.
            let (passes, pass_ticks) = if block.code.repeats() {
                // The first pass fits. Reserve a slot-to-head interlock
                // only between passes. Leave the final wait outstanding.
                let stride = duration + u64::from(block.backedge_wait);
                let filling = u64::from(block.fill_clocks);
                let by_time = 1 + (ticks - duration).saturating_sub(filling) / (stride + filling);
                // Each annulled slot adjusts the 16-bit signed counts once
                // per pass.
                let by_annuls = match block.annuls {
                    0 => u64::MAX,
                    n => i16::MAX as u64 / (u64::from(n) + 1),
                };
                let passes = u16::try_from((room / full as u64).min(by_time).min(by_annuls))
                    .unwrap_or(u16::MAX);
                let pass_ticks = if self.cpu_stall.is_some() {
                    stride
                } else {
                    full as u64
                };
                (passes, pass_ticks)
            } else {
                (1, 0)
            };
            let reserved = duration
                + u64::from(passes.saturating_sub(1)) * (duration + u64::from(block.backedge_wait));
            (
                block.words.len(),
                BlockLimit::Passes(passes),
                pass_ticks,
                reserved,
            )
        } else if let Some((count, limit)) = block.prefix(available, ticks, cop1_disabled) {
            (count, limit, 0, u64::from(block.exits[count].max_ticks))
        } else if cop1_disabled {
            stats.unsupported_region += 1;
            return None;
        } else {
            stats.observation_boundary += 1;
            return None;
        };
        // The PC, kernel mode and, for KSEG0, its cached mapping have
        // been checked above. Only an unchanged, fully checked instruction
        // view covers all prefixes of this block. A TLB write can remap
        // mapped code without touching the I-cache, so a block with
        // mapped words never records a view and always reads them again.
        if !self
            .icache
            .as_ref()
            .is_some_and(|cache| cache.matches_view(block.checked))
        {
            let mut live = [0; MAX_STEPS];
            if block.read_words(self, pc, &mut live[..count]).is_none() {
                stats.instruction_view += 1;
                return None;
            }
            if live[..count] != block.words[..count] {
                stats.changed_code += 1;
                *site = Site::default();
                cache.invalidated += 1;
                return None;
            }
            if count == block.words.len() && block.direct {
                block.checked = self.icache.as_mut()?.view();
            }
        }
        // Fills spend only the clocks left after the reservation. In a
        // full run, rejoins may spend half of them and the instructions
        // left beyond the longest exit position.
        let spare = ticks - reserved;
        let slack = if block.rejoins && matches!(limit, BlockLimit::Passes(1..)) {
            let cap = |n: u64| u16::try_from(n).unwrap_or(u16::MAX).min(i16::MAX as u16);
            Slack {
                retired: cap(available - u64::from(block.longest)),
                ticks: cap(spare / 2),
            }
        } else {
            Slack::default()
        };
        let spare = spare - u64::from(slack.ticks);
        let (progress, fp) = block.run(self, stats, limit, slack, pass_ticks, spare)?;
        let completed = progress.retired;
        let prior = u64::from(progress.prior_passes);
        if block.code.repeats() {
            block.fill_clocks =
                fp.fill_demand
                    .div_ceil(prior + 1)
                    .min(u64::from(cpu_stall::MAX_DATA_LINE_STALL)) as u32;
        }
        let exit = &block.exits[completed];
        #[cfg(test)]
        {
            if completed > full {
                super::ALTERNATE_EXITS.with(|n| n.set(n.get() + 1));
            }
            if block.rejoins {
                super::REJOIN_ENTRIES.with(|n| n.set(n.get() + 1));
            }
            // Annulled likely slots only subtract.
            if block.rejoins && progress.retired_adjust > 0 {
                super::COUNTED_REJOINS.with(|n| n.set(n.get() + 1));
            }
        }
        let total = (prior * full as u64 + u64::from(exit.retired))
            .checked_add_signed(i64::from(progress.retired_adjust))
            .expect("a rejoin adds to the static count");
        // A short exit at a decision can be the annul itself. Only
        // the taken path attempted the slot and could refuse it.
        let redirected = exit.branch.is_some_and(|b| {
            let taken = b.taken(progress.condition);
            if completed == b.slot {
                b.likely && !taken
            } else {
                // Refusal at the first target word leaves the branch
                // complete. The opposite outcome also leaves the path,
                // but does not count as a failed guard. Neither does a
                // return whose live link differs from the followed call.
                let joined = block.joins.iter().find(|p| p.prefix == completed);
                match (b.target, joined) {
                    (Target::LinkRegister, Some(p)) => self.cpu.gpr[31] != p.target.0,
                    _ => taken != joined.is_some(),
                }
            }
        });
        stats.entries += 1;
        stats.data_guard += u64::from(completed < count.min(full) && !redirected);
        stats.side_exits += u64::from(completed < full);
        if total == 0 {
            stats.zero_retirement_entries += 1;
            site.misses += 1;
            if site.misses == MAX_EMPTY_ENTRIES {
                site.pause = RETRY_INTERVAL;
                site.misses = 0;
            }
            return None;
        }
        if site.retained {
            stats.reused_blocks += u64::from(!site.productive);
            stats.reused_retired += total;
        }
        site.productive = true;
        site.recently_used = true;
        site.misses = 0;
        let mut completed_slot = None;
        // A block that continued past an annulled slot can stop right
        // after it. As after stepping, the discarded slot's clock is
        // still owed to the next issue there.
        let annulled = exit.branch.is_some_and(|branch| {
            completed == branch.slot + 1 && branch.likely && !branch.taken(progress.condition)
        });
        self.cpu.pc = VirtualAddress(pc.0.wrapping_add_signed(i64::from(exit.next)));
        if let Some(branch) = exit.branch {
            let end = self.cpu.pc.0 + if completed == branch.slot { 4 } else { 0 };
            let slot = DelaySlot {
                branch_pc: VirtualAddress(end - 8),
                resume_pc: if branch.taken(progress.condition) {
                    match branch.target {
                        Target::Direct(dest) => dest,
                        Target::LinkRegister => VirtualAddress(self.cpu.gpr[31]),
                    }
                } else {
                    VirtualAddress(end)
                },
            };
            if annulled {
                // No slot retired.
            } else if completed > branch.slot {
                self.cpu.pc = slot.resume_pc;
                let word = block.words[branch.slot - usize::from(branch.span)];
                self.completed_slot_hint(slot, word);
                completed_slot = Some(slot);
            } else if redirected {
                // PC+8 is observable before the discarded slot's clock.
                self.cpu.pc = VirtualAddress(end);
                if let Some(stall) = self.cpu_stall.as_mut() {
                    stall.pending = 1;
                }
            } else {
                // The branch retired. Retry the refused instruction as
                // its slot, including exception PC/BD attribution.
                self.cpu.delay_slot = Some(slot);
            }
        }
        stats.retired += total;
        if block.code.repeats() {
            stats.iterations += prior + u64::from(completed == full);
        }
        let stalls = if self.cpu_stall.is_some() {
            let mut producer = exit.producer;
            let mut waits = u64::from(exit.clocks)
                .checked_add_signed(i64::from(progress.clock_adjust - i32::from(annulled)))
                .expect("a rejoin adds to the static clocks")
                + fp.elapsed;
            if prior != 0 {
                let pass = &block.exits[full];
                // If the next head refused, the previous slot is still
                // the last retirement. Its wait depends on the live
                // successor, including its translation and watch.
                if completed == 0 {
                    producer = pass.producer;
                }
                let crossed = prior - u64::from(completed == 0);
                waits += prior * u64::from(pass.clocks) + crossed * u64::from(block.backedge_wait);
            }
            if let Some(producer) = producer {
                self.leave_native_interlock(producer);
            }
            waits
        } else {
            0
        };
        debug_assert!(total + stalls <= ticks);
        self.advance_native_time(total, stalls);
        if let (Some(stall), Some(last)) = (&mut self.cpu_stall, fp.last) {
            *stall = last;
        }
        if fp.owed != 0 {
            self.cpu_stall.as_mut().expect("timed fill").pending += fp.owed;
        }
        if annulled && let Some(stall) = self.cpu_stall.as_mut() {
            // The discarded slot neither fills nor produces.
            debug_assert!(fp.owed == 0 && fp.last.is_none());
            stall.pending = 1;
        }
        Some((total, completed_slot))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cache, HOT, History, VirtualAddress};

    #[test]
    fn a_cold_record_yields_the_first_hot_visit_to_dispatch() {
        let mut engine = super::NativeCpu::default();
        let pc = VirtualAddress(0xffff_ffff_8000_0420);
        let alias = VirtualAddress(pc.0 ^ 0x8004);
        assert_eq!(Cache::index(pc), Cache::index(alias));
        for _ in 0..HOT - 1 {
            assert!(engine.record_block_miss(pc));
        }
        assert!(engine.record_block_miss(alias));
        assert!(engine.record_block_miss(pc));
        assert!(!engine.record_block_miss(pc));
        assert_eq!(engine.blocks.site(pc, false), Some(Cache::index(pc)));
        assert_eq!(engine.blocks.history(pc), History::AwaitingRetry);
        assert!(engine.record_block_miss(pc));
        engine.stop_compiling();
        let index = Cache::index(pc);
        let hits = engine.blocks.sites[index].hits;
        assert!(engine.record_block_miss(pc));
        assert_eq!(engine.blocks.sites[index].hits, hits);
    }

    #[test]
    fn a_capacity_miss_spends_exactly_one_denial() {
        let pc = VirtualAddress(0xffff_ffff_8000_0420);
        let mut engine = super::NativeCpu::default();
        engine.blocks.exhaust_compilation_budget();
        engine.blocks.denied = u16::MAX;
        engine.blocks.invalidated = 1;
        assert!(engine.record_block_miss(pc));
        assert_eq!(engine.blocks.charges, super::MAX_BLOCKS - 1);
        assert_eq!(engine.blocks.denied, 0);
        assert_eq!(engine.blocks.invalidated, 0);
        assert_eq!(engine.blocks.history(pc), History::Cold);
        assert_eq!(engine.blocks.sites[Cache::index(pc)].hits, 0);
    }

    #[test]
    fn the_live_entry_after_a_slot_sees_one_visit_even_with_a_wait() {
        use crate::{Machine, NativeCpu, PhysicalAddress, RunRequest};

        for (slot, debt) in [(0x2529_0001_u32, 0), (0x0129_0019, 4)] {
            // Forward branch, addiu or multu in its slot, then eight
            // additions at the target. The skipped increment is poison.
            let entry = VirtualAddress(0xffff_ffff_8000_1000);
            let pc = VirtualAddress(entry.0 + 12);
            let words = [0x1000_0002, slot, 0x258c_0001];
            // Stop discovery after the additions. ERET must never run.
            let code: Vec<_> = words
                .into_iter()
                .chain([0x254a_0001; 8])
                .chain([0x4200_0018])
                .flat_map(u32::to_be_bytes)
                .collect();
            let mut m =
                Machine::load_kernel_test_program(PhysicalAddress(0x1000), entry, &code).unwrap();
            m.cop0.as_mut().unwrap().config |= 1;
            for offset in [0, 32] {
                m.fetch_instruction(VirtualAddress(entry.0 + offset))
                    .unwrap();
            }
            // Block entry needs a D-cache even on a register-only path.
            m.cached_data_line(entry, PhysicalAddress(0x1000), crate::Access::Load)
                .unwrap();
            m.cpu_stall = Some(Default::default());
            let mut engine = NativeCpu::default();
            for _ in 0..HOT - 2 {
                assert!(engine.blocks.site(pc, false).is_none());
            }
            let index = Cache::index(pc);
            // The threshold visit discovers, the next one enters. A
            // paused hit must count down once even after compilation stops.
            for (lap, generated) in [0, 0, 8, 8, 16].into_iter().enumerate() {
                if lap == 3 {
                    engine.stop_compiling();
                    engine.blocks.sites[index].pause = 1;
                }
                m.cpu.pc = entry;
                let req = RunRequest {
                    stop_at: None,
                    instruction_budget: 10,
                    event_at: None,
                };
                assert_eq!(m.run_native(req, &mut engine).retired, 10);
                let runs = lap as u64 + 1;
                assert_eq!(m.cpu.time.ticks(), runs * (10 + debt));
                assert_eq!(m.cpu.gpr[10], 8 * runs);
                assert_eq!(m.cpu.gpr[12], 0);
                assert_eq!(engine.blocks.sites[index].pause, 0);
                assert_eq!(engine.stats().compiled_regions, u64::from(lap > 0));
                assert_eq!(engine.stats().retired, generated);
                assert_eq!(engine.stats().reference_retired, runs * 10 - generated);
            }
        }
    }

    #[test]
    fn fallthrough_history_uses_real_visits_to_the_same_pc() {
        let mut cache = Cache::default();
        let pc = VirtualAddress(0xffff_ffff_8000_0420);
        let alias = VirtualAddress(pc.0 ^ 0x8004);
        assert_eq!(Cache::index(pc), Cache::index(alias));
        for _ in 0..HOT / 2 {
            assert_eq!(cache.history(pc), History::Cold);
            assert!(cache.site(pc, false).is_none());
        }
        for _ in HOT / 2..HOT - 1 {
            assert_eq!(cache.history(pc), History::Warm);
            assert_eq!(cache.history(alias), History::Cold);
            assert!(cache.site(pc, false).is_none());
        }
        assert!(cache.site(pc, false).is_some());
        // No block was published. The counter now spaces out retries.
        assert_eq!(cache.history(pc), History::AwaitingRetry);
        assert_eq!(cache.history(alias), History::Cold);
    }

    #[test]
    fn a_frequent_entry_can_warm_amid_cold_aliases_without_borrowing_their_visits() {
        let mut cache = Cache::default();
        let hot = VirtualAddress(0xffff_ffff_8000_0420);
        // Flipping these two bits cancels in the folded word index.
        let alias = VirtualAddress(hot.0 ^ 0x8004);
        let mut visits = 0;
        let mut accepted = false;
        'traffic: for _ in 0..HOT {
            for _ in 0..2 {
                visits += 1;
                if cache.site(hot, false).is_some() {
                    accepted = true;
                    break 'traffic;
                }
            }
            assert!(cache.site(alias, false).is_none());
        }
        assert!(accepted && visits >= HOT);

        // Discovery failed. A new dominant PC can still replace it and
        // must earn a full warm-up of its own.
        for _ in 1..HOT {
            assert!(cache.site(alias, false).is_none());
        }
        assert!(cache.site(alias, false).is_some());
    }
}
