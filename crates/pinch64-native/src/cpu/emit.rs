// SPDX-License-Identifier: GPL-3.0-or-later

//! One guest function in Cranelift's IR. Guest registers stay in memory, and
//! [memory accesses](super::access), CACHE operations, floating point, divisions and line fills
//! are calls by default. The research switch below varies only access placement.

use super::function::{
    Function, Kind, accesses, caches, clocks, extended, immediate, kind, most_float_clocks,
    moves_status, opcode, rd, rs, rt, waits,
};
use super::{Access, Helper, Layout, access, helper};
use cranelift_codegen::ir::{
    self, AbiParam, AliasRegion, AliasRegionData, Block, BlockArg, InstBuilder, JumpTableData,
    MemFlagsData, SigRef, Signature, Type, Value,
    condcodes::IntCC,
    types::{I8, I32, I64},
};
use cranelift_codegen::isa::{CallConv, TargetFrontendConfig};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use std::collections::BTreeMap;

/// The register file is addressed from its middle, so that every register is
/// in reach of a one-byte offset on x86-64.
const MIDDLE: i32 = 128;
/// The condition bit of FCSR.
const CONDITION: i64 = 1 << 23;

/// What the exit for the word at an index has to give back, in the fields of
/// one constant. All exits share the code that does it.
const INDEX_BITS: u32 = 11;
const LEFT_BITS: u32 = 13;
/// One exit is for the word after the last.
pub(super) const MOST_WORDS: usize = (1 << INDEX_BITS) - 1;

/// The offset of a guest register from the middle of the file.
fn slot(register: u32) -> i32 {
    8 * register as i32 - MIDDLE
}

/// Where the block at `first` ends, and whether a transfer with its delay
/// slot ends it.
fn extent(function: &Function, first: usize, leads: &[bool]) -> (usize, bool) {
    let words = &function.words;
    let mut end = first;
    while end < words.len() && (end == first || !leads[end]) {
        let word = words[end];
        let next = words.get(end + 1).copied();
        match kind(word) {
            Kind::Plain => {
                // An access waits for the next word, which has to be known
                // unless it lies on another page.
                if accesses(word) && next.is_none() && !ends_page(function.pc(end)) {
                    break;
                }
                end += 1;
            }
            Kind::Interpreted => break,
            kind => {
                let transfers = next.is_some_and(|slot| {
                    // The link is written after the slot has run.
                    let link = link(kind, word);
                    let names_link = link != 0
                        && slot != 0
                        && (link == rs(slot)
                            || link == rt(slot)
                            || opcode(slot) == 0 && link == rd(slot));
                    self::kind(slot) == Kind::Plain
                        && opcode(slot) != 0x10
                        && !caches(slot)
                        && !names_link
                });
                return (end, transfers && !function.idles(end));
            }
        }
    }
    (end, false)
}

/// A word that ends a page is taken not to wait.
fn ends_page(pc: u32) -> bool {
    pc & 0xffc == 0xffc
}

/// The register that takes the return address.
fn link(kind: Kind, word: u32) -> u32 {
    match kind {
        Kind::Call => 31,
        Kind::CallRegister => rd(word),
        Kind::Branch | Kind::BranchLikely if opcode(word) == 1 && rt(word) & 0x10 != 0 => 31,
        _ => 0,
    }
}

/// The words where control may enter: blocks that run something.
pub(super) fn entries(function: &Function) -> Vec<usize> {
    let leads = function.leaders();
    (0..leads.len())
        .filter(|&first| {
            leads[first] && !function.waits_from(first) && {
                let (end, transfers) = extent(function, first, &leads);
                end != first || transfers
            }
        })
        .collect()
}

/// Sample once at CPU compiler startup. Placement changes no guest counters.
pub(super) static PLACEMENT: std::sync::LazyLock<Placement> =
    std::sync::LazyLock::new(|| match std::env::var("PINCH64_INLINE").as_deref() {
        Ok("all") => Placement::All,
        Ok("loops") => Placement::Loops,
        _ => Placement::Shared,
    });

pub(super) enum Placement {
    Shared,
    Loops,
    All,
}

impl Placement {
    /// Use backward branches as a cheap proxy for hot code. Include the
    /// delay slot. This needs no run-time instrumentation or recompilation.
    fn sites(&self, function: &Function) -> Vec<bool> {
        // Respect the same host restriction as access::compile.
        if cfg!(target_endian = "big") {
            return Vec::new();
        }
        let count = function.words.len();
        match self {
            Self::Shared => Vec::new(),
            Self::All => vec![true; count],
            Self::Loops => {
                let mut sites = vec![false; count];
                for (end, &word) in function.words.iter().enumerate() {
                    if matches!(kind(word), Kind::Branch | Kind::BranchLikely | Kind::Jump)
                        && let Some(start) = function.target(end).and_then(|pc| function.index(pc))
                        && start <= end
                    {
                        sites[start..(end + 2).min(count)].fill(true);
                    }
                }
                sites
            }
        }
    }
}

struct Emitter<'a, 'b> {
    inline: Vec<bool>,
    function: &'a Function,
    layout: &'a Layout,
    b: FunctionBuilder<'b>,
    /// By the index of their first word.
    // Ordered maps keep both lookup counts and exit order stable in training.
    blocks: BTreeMap<usize, Block>,
    state: Value,
    /// Memory that this code only reads: what the state refers to must be
    /// read again after a call, but not after a store.
    constant: AliasRegion,
    helpers: Value,
    signature: SigRef,
    /// The table of shared loads and stores, and their signature.
    accesses: Value,
    access: SigRef,
    /// Leaves with an address where the caller goes on.
    next: Block,
    /// Blocks that leave before a word, by their packed constant.
    exits: BTreeMap<i64, Block>,
    fills: Vec<Fill>,
}

/// A line of the instruction cache that is absent, out of line.
struct Fill {
    at: Block,
    pc: u32,
    back: Block,
    /// Where to go if that took more than the time left.
    late: Block,
}

impl Emitter<'_, '_> {
    fn constant(&mut self, value: i64) -> Value {
        self.b.ins().iconst(I64, value)
    }

    fn field(&mut self, kind: Type, offset: usize) -> Value {
        self.b
            .ins()
            .load(kind, MemFlagsData::trusted(), self.state, offset as i32)
    }

    /// A reference or other field that this code does not change.
    fn fixed(&mut self, kind: Type, offset: usize) -> Value {
        let flags = MemFlagsData::trusted().with_alias_region(Some(self.constant));
        self.b.ins().load(kind, flags, self.state, offset as i32)
    }

    fn pointer(&mut self, offset: usize) -> Value {
        self.fixed(I64, offset)
    }

    /// The middle of the register file.
    fn registers(&mut self) -> Value {
        let registers = self.pointer(self.layout.gpr);
        self.b.ins().iadd_imm_s(registers, i64::from(MIDDLE))
    }

    fn add(&mut self, offset: usize, amount: i64) {
        if amount != 0 {
            let value = self.field(I64, offset);
            let value = self.b.ins().iadd_imm_s(value, amount);
            self.set_field(offset, value);
        }
    }

    fn set_field(&mut self, offset: usize, value: Value) {
        self.b
            .ins()
            .store(MemFlagsData::trusted(), value, self.state, offset as i32);
    }

    fn get(&mut self, register: u32) -> Value {
        self.get_as(I64, register)
    }

    fn get32(&mut self, register: u32) -> Value {
        self.get_as(I32, register)
    }

    fn get_as(&mut self, kind: Type, register: u32) -> Value {
        if register == 0 {
            return self.b.ins().iconst(kind, 0);
        }
        let registers = self.registers();
        self.b
            .ins()
            .load(kind, MemFlagsData::trusted(), registers, slot(register))
    }

    fn set(&mut self, register: u32, value: Value) {
        if register != 0 {
            let registers = self.registers();
            self.b
                .ins()
                .store(MemFlagsData::trusted(), value, registers, slot(register));
        }
    }

    fn set32(&mut self, register: u32, value: Value) {
        let value = self.b.ins().sextend(I64, value);
        self.set(register, value);
    }

    fn set_flag(&mut self, register: u32, condition: IntCC, a: Value, b: Value) {
        let value = self.b.ins().icmp(condition, a, b);
        let value = self.b.ins().uextend(I64, value);
        self.set(register, value);
    }

    /// Call a helper with an address or word and another value. It returns
    /// whether it did its work.
    fn call(&mut self, helper: usize, first: Value, second: Value) -> Value {
        let offset = (helper * size_of::<Helper>()) as i32;
        let callee = self
            .b
            .ins()
            .load(I64, MemFlagsData::trusted(), self.helpers, offset);
        let arguments = [self.state, first, second];
        let call = self
            .b
            .ins()
            .call_indirect(self.signature, callee, &arguments);
        self.b.inst_results(call)[0]
    }

    /// The same for a load or store that functions share.
    fn access(&mut self, opcode: u32, address: Value, value: Value) -> Value {
        let offset = (helper::access(opcode) * size_of::<Access>()) as i32;
        let trusted = MemFlagsData::trusted();
        let callee = self.b.ins().load(I64, trusted, self.accesses, offset);
        let arguments = [self.state, address, value, self.helpers];
        let i = self.b.ins();
        let call = i.call_indirect(self.access, callee, &arguments);
        self.b.inst_results(call)[0]
    }

    fn inline_access(&mut self, op: u32, address: Value, value: Value, exit: Block) {
        let slow = self.b.create_block();
        let on = self.b.create_block();
        self.b.set_cold_block(slow);
        access::hit(
            &mut self.b,
            self.layout,
            self.state,
            op,
            address,
            value,
            slow,
        );
        self.b.ins().jump(on, &[]);

        self.b.switch_to_block(slow);
        let done = self.call(helper::access(op), address, value);
        self.b.ins().brif(done, on, &[], exit, &[]);
        self.b.switch_to_block(on);
    }

    /// Leave before the word at `index`. Its block took this much time and
    /// counted these waits in advance for the words from there on.
    fn exit(&mut self, index: usize, left: u32, stalls: u32) -> Block {
        assert!(index < 1 << INDEX_BITS && left < 1 << LEFT_BITS);
        let packed = index as i64
            | i64::from(left) << INDEX_BITS
            | i64::from(stalls) << (INDEX_BITS + LEFT_BITS);
        if let Some(&block) = self.exits.get(&packed) {
            return block;
        }
        let block = self.b.create_block();
        self.b.set_cold_block(block);
        self.exits.insert(packed, block);
        block
    }

    /// Go on in a new block if the value is not 0.
    fn require(&mut self, value: Value, exit: Block) {
        let on = self.b.create_block();
        self.b.ins().brif(value, on, &[], exit, &[]);
        self.b.switch_to_block(on);
    }

    /// Go on in a new block if the value is 0.
    fn refuse(&mut self, value: Value, exit: Block) {
        let on = self.b.create_block();
        self.b.ins().brif(value, exit, &[], on, &[]);
        self.b.switch_to_block(on);
    }

    /// The block of a guest address in this function, or a new one and `true`.
    fn block_at(&mut self, pc: i64) -> (Block, bool) {
        let known = self
            .function
            .index(pc)
            .and_then(|index| self.blocks.get(&index));
        match known {
            Some(&block) => (block, false),
            None => (self.b.create_block(), true),
        }
    }

    fn go(&mut self, pc: i64) {
        let (block, new) = self.block_at(pc);
        self.b.ins().jump(block, &[]);
        if new {
            self.b.switch_to_block(block);
            self.leave(pc);
        }
    }

    /// The word at PC completed: record its cache line, and fill it if absent.
    /// `late`: where to go if no time is left then. Without it, code goes on.
    fn fetched(&mut self, pc: u32, late: Option<Block>) {
        let lines = self.pointer(self.layout.fetched);
        let index = pc >> 5 & 511;
        let held = self
            .b
            .ins()
            .load(I32, MemFlagsData::trusted(), lines, 4 * index as i32);
        let absent = if self.function.mapped() {
            let page = self.fixed(I32, self.layout.code_page);
            let line = self.b.ins().ushr_imm_s(page, 5);
            let line = self.b.ins().iadd_imm_s(line, i64::from(pc >> 5 & 127) + 1);
            self.b.ins().icmp(IntCC::NotEqual, held, line)
        } else {
            let line = i64::from((pc & 0x1fff_ffff) >> 5) + 1;
            self.b.ins().icmp_imm_s(IntCC::NotEqual, held, line)
        };
        let (at, back) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(at);
        self.b.ins().brif(absent, at, &[], back, &[]);
        self.fills.push(Fill {
            at,
            pc,
            back,
            late: late.unwrap_or(back),
        });
        self.b.switch_to_block(back);
    }

    /// Run a word that transfers no control, or leave before it has any effect.
    fn word(&mut self, index: usize, exit: Block) {
        let word = self.function.words[index];
        let (op, s, t) = (opcode(word), rs(word), rt(word));
        if op == 0 {
            return self.special(index, exit);
        }
        if accesses(word) {
            let base = self.get(s);
            let address = self.b.ins().iadd_imm_s(base, immediate(word));
            let value = match op {
                0x28 | 0x29 | 0x2b | 0x3f => self.get(t),
                0x22 | 0x26 | 0x2a | 0x2e => self.constant(i64::from(word)),
                _ => self.constant(i64::from(t)),
            };
            // Loads to register 0 have no effect there.
            let done = if access::shares(op) && !(t == 0 && matches!(op, 0x20..0x28 | 0x37)) {
                if self.inline.get(index) == Some(&true) {
                    return self.inline_access(op, address, value, exit);
                }
                self.access(op, address, value)
            } else {
                self.call(helper::access(op), address, value)
            };
            return self.require(done, exit);
        }
        if caches(word) {
            let base = self.get(s);
            let address = self.b.ins().iadd_imm_s(base, immediate(word));
            let operation = self.constant(i64::from(t));
            let done = self.call(helper::CACHE, address, operation);
            return self.require(done, exit);
        }
        match op {
            0x10 => return self.call_for_word(helper::STATUS, index, exit),
            0x11 => return self.call_for_word(helper::float(word), index, exit),
            _ => {}
        }
        let unsigned = i64::from(word as u16);
        match op {
            0x08 => {
                let a = self.get32(s);
                let b = self.b.ins().iconst(I32, immediate(word));
                let (sum, overflow) = self.b.ins().sadd_overflow(a, b);
                self.refuse(overflow, exit);
                self.set32(t, sum);
            }
            0x09 => {
                let a = self.get32(s);
                let sum = self.b.ins().iadd_imm_s(a, immediate(word));
                self.set32(t, sum);
            }
            0x0a | 0x0b => {
                let (a, b) = (self.get(s), self.constant(immediate(word)));
                let condition = if op == 0x0a {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                self.set_flag(t, condition, a, b);
            }
            0x0c..=0x0e => {
                let a = self.get(s);
                let i = self.b.ins();
                let value = match op {
                    0x0c => i.band_imm_s(a, unsigned),
                    0x0d => i.bor_imm_s(a, unsigned),
                    _ => i.bxor_imm_s(a, unsigned),
                };
                self.set(t, value);
            }
            0x0f => {
                let value = self.constant(extended(word << 16));
                self.set(t, value);
            }
            0x19 => {
                let a = self.get(s);
                let sum = self.b.ins().iadd_imm_s(a, immediate(word));
                self.set(t, sum);
            }
            _ => unreachable!("{word:08x} is not plain"),
        }
    }

    fn call_for_word(&mut self, helper: usize, index: usize, exit: Block) {
        let word = self.constant(i64::from(self.function.words[index]));
        let pc = self.constant(i64::from(self.function.pc(index)));
        let done = self.call(helper, word, pc);
        self.require(done, exit);
    }

    fn special(&mut self, index: usize, exit: Block) {
        let word = self.function.words[index];
        let (s, t, d, shift) = (rs(word), rt(word), rd(word), i64::from(word >> 6 & 31));
        let (hi, lo) = (self.layout.hi, self.layout.lo);
        let function = word & 63;
        match function {
            0x11 | 0x13 => {
                let value = self.get(s);
                return self.set_product(if function == 0x11 { hi } else { lo }, value);
            }
            0x18 | 0x19 => {
                // The VR4300 uses all of rs and 35 bits of rt.
                let (a, b) = if function == 0x18 {
                    let (a, b) = (self.get(s), self.get(t));
                    let b = self.b.ins().ishl_imm_s(b, 29);
                    (a, self.b.ins().sshr_imm_s(b, 29))
                } else {
                    let (a, b) = (self.get32(s), self.get32(t));
                    (self.b.ins().uextend(I64, a), self.b.ins().uextend(I64, b))
                };
                let product = self.b.ins().imul(a, b);
                let high = self.b.ins().sshr_imm_s(product, 32);
                let low = self.b.ins().ireduce(I32, product);
                let low = self.b.ins().sextend(I64, low);
                self.set_product(hi, high);
                return self.set_product(lo, low);
            }
            0x1c | 0x1d => {
                let (a, b) = (self.get(s), self.get(t));
                let low = self.b.ins().imul(a, b);
                let high = if function == 0x1c {
                    self.b.ins().smulhi(a, b)
                } else {
                    self.b.ins().umulhi(a, b)
                };
                self.set_product(hi, high);
                return self.set_product(lo, low);
            }
            0x1a | 0x1b | 0x1e | 0x1f => return self.call_for_word(helper::DIVIDE, index, exit),
            0x20 | 0x22 => {
                let (a, b) = (self.get32(s), self.get32(t));
                let (value, overflow) = if function == 0x20 {
                    self.b.ins().sadd_overflow(a, b)
                } else {
                    self.b.ins().ssub_overflow(a, b)
                };
                self.refuse(overflow, exit);
                return self.set32(d, value);
            }
            // An untaken TEQ, as after a division.
            0x34 => {
                let (a, b) = (self.get(s), self.get(t));
                let traps = self.b.ins().icmp(IntCC::Equal, a, b);
                return self.refuse(traps, exit);
            }
            _ if d == 0 => return,
            0x10 | 0x12 => {
                let from = self.pointer(if function == 0x10 { hi } else { lo });
                let value = self.b.ins().load(I64, MemFlagsData::trusted(), from, 0);
                return self.set(d, value);
            }
            // SRA and SRAV shift the whole register.
            0x03 => {
                let b = self.get(t);
                let value = self.b.ins().sshr_imm_s(b, shift);
                let value = self.b.ins().ireduce(I32, value);
                return self.set32(d, value);
            }
            0x07 => {
                let (a, b) = (self.get(s), self.get(t));
                let a = self.b.ins().band_imm_s(a, 31);
                let value = self.b.ins().sshr(b, a);
                let value = self.b.ins().ireduce(I32, value);
                return self.set32(d, value);
            }
            0x2a | 0x2b => {
                let (a, b) = (self.get(s), self.get(t));
                let condition = if function == 0x2a {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                return self.set_flag(d, condition, a, b);
            }
            _ => {}
        }
        if matches!(function, 0x00 | 0x02 | 0x04 | 0x06 | 0x21 | 0x23) {
            let (a, b) = (self.get32(s), self.get32(t));
            let i = self.b.ins();
            // Cranelift takes the shift modulo the width, as the VR4300 does.
            let value = match function {
                0x00 => i.ishl_imm_s(b, shift),
                0x02 => i.ushr_imm_s(b, shift),
                0x04 => i.ishl(b, a),
                0x06 => i.ushr(b, a),
                0x21 => i.iadd(a, b),
                _ => i.isub(a, b),
            };
            return self.set32(d, value);
        }
        let (a, b) = (self.get(s), self.get(t));
        let i = self.b.ins();
        let value = match function {
            0x14 => i.ishl(b, a),
            0x16 => i.ushr(b, a),
            0x17 => i.sshr(b, a),
            0x24 => i.band(a, b),
            0x25 => i.bor(a, b),
            0x26 => i.bxor(a, b),
            0x27 => {
                let either = i.bor(a, b);
                self.b.ins().bnot(either)
            }
            0x2d => i.iadd(a, b),
            0x2f => i.isub(a, b),
            0x38 => i.ishl_imm_s(b, shift),
            0x3a => i.ushr_imm_s(b, shift),
            0x3b => i.sshr_imm_s(b, shift),
            0x3c => i.ishl_imm_s(b, shift + 32),
            0x3e => i.ushr_imm_s(b, shift + 32),
            0x3f => i.sshr_imm_s(b, shift + 32),
            _ => unreachable!("{word:08x} is not plain"),
        };
        self.set(d, value);
    }

    /// Set HI or LO.
    fn set_product(&mut self, half: usize, value: Value) {
        let to = self.pointer(half);
        self.b.ins().store(MemFlagsData::trusted(), value, to, 0);
    }

    /// Whether a branch is taken.
    fn condition(&mut self, word: u32) -> Value {
        let (op, t) = (opcode(word), rt(word));
        if op == 0x11 {
            let from = self.pointer(self.layout.fcsr);
            let fcsr = self.b.ins().load(I32, MemFlagsData::trusted(), from, 0);
            let holds = self.b.ins().band_imm_s(fcsr, CONDITION);
            let condition = if t & 1 != 0 {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            };
            return self.b.ins().icmp_imm_s(condition, holds, 0);
        }
        let a = self.get(rs(word));
        let condition = match op {
            1 if t & 1 != 0 => IntCC::SignedGreaterThanOrEqual,
            1 => IntCC::SignedLessThan,
            0x04 | 0x14 => IntCC::Equal,
            0x05 | 0x15 => IntCC::NotEqual,
            0x06 | 0x16 => IntCC::SignedLessThanOrEqual,
            _ => IntCC::SignedGreaterThan,
        };
        if matches!(op, 4 | 5 | 0x14 | 0x15) && t != 0 {
            let b = self.get(t);
            self.b.ins().icmp(condition, a, b)
        } else {
            self.b.ins().icmp_imm_s(condition, a, 0)
        }
    }

    /// The words from `first` to where its block ends. The whole block takes
    /// its time at the start, at its most.
    fn block(&mut self, first: usize, leads: &[bool]) {
        let words = &self.function.words;
        let (end, transfers) = extent(self.function, first, leads);
        if end == first && !transfers || self.function.waits_from(first) {
            let exit = self.exit(first, 0, 0);
            self.b.ins().jump(exit, &[]);
            return;
        }
        let last = if transfers { end + 2 } else { end };
        // For each word, the time it takes at its most and the waits of it
        // that are known.
        let costs: Vec<(u32, u32)> = (first..last)
            .map(|index| {
                let word = words[index];
                let slot = transfers && index == end + 1;
                let mut waited = clocks(word);
                if accesses(word) && !slot && !ends_page(self.function.pc(index)) {
                    waited += waits(word, words[index + 1]);
                }
                (1 + waited + most_float_clocks(word), waited)
            })
            .collect();
        let from = |index: usize| {
            costs[index - first..]
                .iter()
                .fold((0, 0), |sum, cost| (sum.0 + cost.0, sum.1 + cost.1))
        };
        let (time, stalls) = from(first);
        let exit = self.exit(first, 0, 0);
        let left = self.field(I64, self.layout.left);
        let short = self
            .b
            .ins()
            .icmp_imm_s(IntCC::SignedLessThan, left, i64::from(time));
        self.refuse(short, exit);
        let left = self.b.ins().iadd_imm_s(left, -i64::from(time));
        self.set_field(self.layout.left, left);
        self.add(self.layout.stalls, i64::from(stalls));
        // Moves of Status record no line, so the first other word of a line
        // does it.
        let mut due = true;
        for index in first..end {
            let pc = self.function.pc(index);
            let (left, stalls) = from(index);
            let exit = self.exit(index, left, stalls);
            self.word(index, exit);
            // CACHE may have ended the record of its own line.
            due |= pc.is_multiple_of(32) || caches(self.function.words[index]);
            if due && !moves_status(self.function.words[index]) {
                due = false;
                let (left, stalls) = from(index + 1);
                let late = self.exit(index + 1, left, stalls);
                self.fetched(pc, Some(late));
            }
        }
        if transfers {
            let (left, stalls) = from(end);
            let exit = self.exit(end, left, stalls);
            self.transfer(end, exit, due, costs[end + 1 - first]);
        } else if end >= self.function.words.len() || leads[end] {
            self.go(self.function.address(end));
        } else {
            let exit = self.exit(end, 0, 0);
            self.b.ins().jump(exit, &[]);
        }
    }

    /// A branch or jump and its delay slot. `due`: its line is not recorded
    /// yet. `slot`: what the block counted for the slot.
    fn transfer(&mut self, index: usize, exit: Block, due: bool, slot: (u32, u32)) {
        let (word, pc) = (self.function.words[index], self.function.pc(index));
        let (kind, after) = (kind(word), self.function.address(index + 2));
        let due = due || pc.is_multiple_of(32);
        if opcode(word) == 0x11 {
            let usable = self.fixed(I8, self.layout.cop1);
            self.require(usable, exit);
        }
        let register = match kind {
            Kind::JumpRegister | Kind::CallRegister => Some(self.get(rs(word))),
            _ => None,
        };
        let always = !matches!(kind, Kind::Branch | Kind::BranchLikely) || word >> 16 == 0x1000;
        let taken = if always {
            None
        } else {
            Some(self.condition(word))
        };
        let link = link(kind, word);
        if let (Kind::BranchLikely, Some(taken)) = (kind, taken) {
            let (yes, no) = (self.b.create_block(), self.b.create_block());
            self.b.ins().brif(taken, yes, &[], no, &[]);
            // The slot is skipped, and with it its time.
            self.b.switch_to_block(no);
            self.set_link(link, after);
            if due {
                self.fetched(pc, None);
            }
            self.add(self.layout.left, i64::from(slot.0));
            self.add(self.layout.stalls, -i64::from(slot.1));
            self.go(after);
            self.b.switch_to_block(yes);
        }
        if self.function.words[index + 1] != 0 {
            self.word(index + 1, exit);
        }
        if due {
            self.fetched(pc, None);
        }
        if pc.wrapping_add(4).is_multiple_of(32) {
            self.fetched(pc.wrapping_add(4), None);
        }
        self.set_link(link, after);
        if let Some(target) = register {
            self.b.ins().jump(self.next, &[BlockArg::Value(target)]);
            return;
        }
        let target = self.function.target(index).expect("not by a register");
        if let (Kind::Branch, Some(taken)) = (kind, taken) {
            let (yes, yes_new) = self.block_at(target);
            let (no, no_new) = self.block_at(after);
            self.b.ins().brif(taken, yes, &[], no, &[]);
            if yes_new {
                self.b.switch_to_block(yes);
                self.leave(target);
            }
            if no_new {
                self.b.switch_to_block(no);
                self.leave(after);
            }
        } else {
            self.go(target);
        }
    }

    fn set_link(&mut self, link: u32, after: i64) {
        if link != 0 {
            let after = self.constant(after);
            self.set(link, after);
        }
    }

    fn leave(&mut self, pc: i64) {
        let pc = self.constant(pc);
        self.b.ins().jump(self.next, &[BlockArg::Value(pc)]);
    }
}

/// An [`Entry`](super::Entry).
pub(super) fn build(
    function: &Function,
    layout: &Layout,
    into: &mut ir::Function,
    builder: &mut FunctionBuilderContext,
    convention: CallConv,
    target: TargetFrontendConfig,
) {
    let signature = |parameters: &[Type]| Signature {
        params: parameters.iter().map(|&kind| AbiParam::new(kind)).collect(),
        returns: vec![AbiParam::new(I32)],
        call_conv: convention,
    };
    into.signature = signature(&[I64, I64, I64]);
    let mut b = FunctionBuilder::new(into, builder);
    let access = b.import_signature(signature(&[I64, I64, I64, I64]));
    let signature = b.import_signature(signature(&[I64, I64, I64]));
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let [state, helpers, accesses] = *b.block_params(entry) else {
        unreachable!()
    };
    let trusted = MemFlagsData::trusted();
    let constant = b.func.dfg.alias_regions.insert(AliasRegionData {
        user_id: 0,
        description: "constant".into(),
    });

    let (out, next, interpret, done) = (
        b.create_block(),
        b.create_block(),
        b.create_block(),
        b.create_block(),
    );
    b.append_block_param(out, I64);
    b.append_block_param(next, I64);
    b.append_block_param(done, I32);
    let leads = function.leaders();
    let blocks: BTreeMap<usize, Block> = (0..leads.len())
        .filter(|&index| leads[index])
        .map(|index| (index, b.create_block()))
        .collect();

    // The caller enters at any leader.
    let pc = b.ins().load(I32, trusted, state, layout.pc as i32);
    let index = b.ins().iadd_imm_s(pc, -extended(function.start));
    let index = b.ins().ushr_imm_s(index, 2);
    let last = leads.iter().rposition(|&lead| lead).expect("the first");
    let table: Vec<_> = (0..=last)
        .map(|index| {
            b.func
                .dfg
                .block_call(*blocks.get(&index).unwrap_or(&interpret), &[])
        })
        .collect();
    let other = b.func.dfg.block_call(interpret, &[]);
    let table = b.create_jump_table(JumpTableData::new(other, &table));
    b.ins().br_table(index, table);

    let mut emitter = Emitter {
        inline: PLACEMENT.sites(function),
        function,
        layout,
        b,
        blocks,
        state,
        constant,
        helpers,
        signature,
        accesses,
        access,
        next,
        exits: BTreeMap::new(),
        fills: Vec::new(),
    };
    for first in (0..leads.len()).filter(|&index| leads[index]) {
        let block = emitter.blocks[&first];
        emitter.b.switch_to_block(block);
        emitter.block(first, &leads);
    }
    for Fill { at, pc, back, late } in std::mem::take(&mut emitter.fills) {
        emitter.b.switch_to_block(at);
        let pc = emitter.constant(i64::from(pc));
        let zero = emitter.constant(0);
        let in_time = emitter.call(helper::LINE, pc, zero);
        if late == back {
            emitter.b.ins().jump(back, &[]);
        } else {
            emitter.b.ins().brif(in_time, back, &[], late, &[]);
        }
    }
    for (packed, block) in std::mem::take(&mut emitter.exits) {
        emitter.b.switch_to_block(block);
        let packed = emitter.constant(packed);
        emitter.b.ins().jump(out, &[BlockArg::Value(packed)]);
    }

    emitter.b.switch_to_block(out);
    emitter.b.set_cold_block(out);
    let packed = emitter.b.block_params(out)[0];
    let index = emitter.b.ins().band_imm_s(packed, (1 << INDEX_BITS) - 1);
    let offset = emitter.b.ins().ishl_imm_s(index, 2);
    let pc = emitter.b.ins().iadd_imm_s(offset, extended(function.start));
    emitter.set_field(layout.pc, pc);
    let back = emitter.b.ins().ushr_imm_s(packed, i64::from(INDEX_BITS));
    let back = emitter.b.ins().band_imm_s(back, (1 << LEFT_BITS) - 1);
    let left = emitter.field(I64, layout.left);
    let left = emitter.b.ins().iadd(left, back);
    emitter.set_field(layout.left, left);
    let back = emitter
        .b
        .ins()
        .ushr_imm_s(packed, i64::from(INDEX_BITS + LEFT_BITS));
    let stalls = emitter.field(I64, layout.stalls);
    let stalls = emitter.b.ins().isub(stalls, back);
    emitter.set_field(layout.stalls, stalls);
    emitter.b.ins().jump(interpret, &[]);

    let mut b = emitter.b;
    b.switch_to_block(next);
    let pc = b.block_params(next)[0];
    b.ins().store(trusted, pc, state, layout.pc as i32);
    let on = b.ins().iconst(I32, 1);
    b.ins().jump(done, &[BlockArg::Value(on)]);
    b.switch_to_block(interpret);
    let stop = b.ins().iconst(I32, 0);
    b.ins().jump(done, &[BlockArg::Value(stop)]);
    b.switch_to_block(done);
    let result = b.block_params(done)[0];
    b.ins().return_(&[result]);
    b.seal_all_blocks();
    b.finalize(target);
}
