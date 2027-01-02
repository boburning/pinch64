// SPDX-License-Identifier: GPL-3.0-or-later

//! The loads and stores that all compiled functions share. Each completes
//! here if its line is among the [`Hits`], and calls the host for the rest.
//! One routine for each opcode keeps the functions small: code that is spread
//! over every access costs more in instruction cache misses than it saves.

use super::{Access, Helper, Helpers, Layout, helper};
use crate::{Allocation, CompileError, definition_error, host_module};
use cranelift_codegen::ir::{
    self, AbiParam, InstBuilder, MemFlagsData, Signature, Type, UserFuncName, Value,
    condcodes::IntCC,
    types::{I8, I32, I64},
};
use cranelift_codegen::isa::{CallConv, TargetFrontendConfig};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{Linkage, Module};
use std::ffi::c_void;
use std::mem::offset_of;

/// Bytes in a line of the data cache, and how many lines it has.
const LINE: u32 = 16;
const LINES: usize = 512;
/// No line has this address.
const NONE: u32 = LINE / 2;

/// The lines that compiled code may load from or store to by itself, because
/// the host has nothing to do for it but the access: no time to take, no
/// record to change and nothing to refuse. The host says which, and takes
/// that back before it stops being true.
#[repr(C)]
pub struct Hits {
    /// By the index of the line: its guest address, and the difference to its
    /// physical one.
    loads: [[u32; 2]; LINES],
    /// The same address if stores may go there too.
    stores: [u32; LINES],
    ram_bytes: u32,
}

impl Hits {
    /// None yet, for RDRAM of this size.
    pub fn new(ram_bytes: usize) -> Self {
        Self {
            loads: [[NONE, 0]; LINES],
            stores: [NONE; LINES],
            ram_bytes: ram_bytes.try_into().expect("a console's RDRAM"),
        }
    }

    pub fn clear(&mut self) {
        self.loads.fill([NONE, 0]);
        self.clear_stores();
    }

    pub fn clear_stores(&mut self) {
        self.stores.fill(NONE);
    }

    /// Take back the line at an index.
    #[inline(always)]
    pub fn forget(&mut self, index: usize) {
        self.loads[index][0] = NONE;
        self.forget_stores(index);
    }

    #[inline(always)]
    pub fn forget_stores(&mut self, index: usize) {
        self.stores[index] = NONE;
    }

    /// Allow loads, and perhaps stores, in the line of a guest address, which
    /// lies at `physical`. Only the sign-extended address counts.
    #[inline(always)]
    pub fn allow(&mut self, address: u32, physical: u32, stores: bool) {
        let (line, place) = (address & !(LINE - 1), physical & !(LINE - 1));
        // Compiled code relies on this.
        assert!(place < self.ram_bytes && self.ram_bytes.is_multiple_of(LINE));
        let index = (address / LINE) as usize % LINES;
        self.loads[index] = [line, place.wrapping_sub(line)];
        self.stores[index] = if stores { line } else { NONE };
    }

    /// For each line, its guest and physical addresses and whether stores are
    /// allowed.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, bool)> {
        let lines = self.loads.iter().zip(&self.stores);
        lines
            .filter(|([line, _], _)| *line != NONE)
            .map(|(&[line, delta], &store)| (line, line.wrapping_add(delta), store == line))
    }

    /// Whether all allowed accesses stay within memory of these lengths.
    #[inline(always)]
    pub(super) fn fit(&self, ram: usize, hidden: usize, written: usize) -> bool {
        let bytes = self.ram_bytes as usize;
        ram >= bytes && hidden >= bytes / 2 && written >= bytes.div_ceil(64 * 0x1000)
    }
}

/// The opcodes with a shared access. LWL, LWR, SWL and SWR have none.
const SHARED: [u32; 15] = [
    0x20, 0x21, 0x23, 0x24, 0x25, 0x27, 0x28, 0x29, 0x2b, 0x31, 0x35, 0x37, 0x39, 0x3d, 0x3f,
];

pub(super) fn shares(opcode: u32) -> bool {
    SHARED.contains(&opcode)
}

/// What compiled functions call for loads and stores, by the opcode from 0x20.
pub(super) type Accesses = [Access; 32];

/// Leaves the word to the interpreter.
pub(super) unsafe extern "C" fn refuse(_: *mut c_void, _: u64, _: u64, _: *const Helpers) -> u32 {
    0
}

/// Compile the shared accesses for one layout, and put them in `table`, which
/// may use them as long as the allocation exists.
pub(super) fn compile(layout: &Layout, table: &mut Accesses) -> Result<Allocation, CompileError> {
    if cfg!(target_endian = "big") {
        return Err("this code is for little-endian hosts".into());
    }
    let mut allocation = host_module()?;
    let module = allocation.0.as_mut().expect("new module");
    let mut context = module.make_context();
    let mut builder = FunctionBuilderContext::new();
    let (convention, target) = (module.isa().default_call_conv(), module.target_config());
    let mut made = Vec::with_capacity(SHARED.len());
    for opcode in SHARED {
        context.func.name = UserFuncName::user(0, opcode);
        let into = &mut context.func;
        build(opcode, layout, into, &mut builder, convention, target);
        let name = format!("access_{opcode:x}");
        let id = module
            .declare_function(&name, Linkage::Local, &context.func.signature)
            .map_err(definition_error)?;
        module
            .define_function(id, &mut context)
            .map_err(definition_error)?;
        module.clear_context(&mut context);
        made.push((opcode, id));
    }
    module
        .finalize_definitions()
        .map_err(|error| CompileError::Publication(error.to_string()))?;
    for (opcode, id) in made {
        let code = module.get_finalized_function(id);
        // SAFETY: This finalized function has exactly the Access signature in
        // the host's ABI.
        table[helper::access(opcode)] = unsafe { std::mem::transmute::<*const u8, Access>(code) };
    }
    Ok(allocation)
}

struct Emitter<'a, 'b> {
    layout: &'a Layout,
    b: &'a mut FunctionBuilder<'b>,
    state: Value,
    /// Everything else.
    slow: ir::Block,
}

impl Emitter<'_, '_> {
    fn field(&mut self, kind: Type, offset: usize) -> Value {
        let trusted = MemFlagsData::trusted();
        self.b.ins().load(kind, trusted, self.state, offset as i32)
    }

    /// From one of the host's arrays, which may start anywhere.
    fn load(&mut self, kind: Type, from: Value) -> Value {
        let flags = MemFlagsData::new().with_notrap();
        self.b.ins().load(kind, flags, from, 0)
    }

    fn store(&mut self, value: Value, to: Value) {
        let flags = MemFlagsData::new().with_notrap();
        self.b.ins().store(flags, value, to, 0);
    }

    /// The address of an element of 1 << `scale` bytes.
    fn element(&mut self, array: Value, index: Value, scale: i64) -> Value {
        let offset = self.b.ins().ishl_imm_s(index, scale);
        self.b.ins().iadd(array, offset)
    }

    /// Go on in a new block if the condition holds.
    fn require(&mut self, condition: Value) {
        let on = self.b.create_block();
        self.b.ins().brif(condition, on, &[], self.slow, &[]);
        self.b.switch_to_block(on);
    }

    /// The physical address of a line that is a hit.
    fn place(&mut self, address: Value, bytes: i64, store: bool) -> Value {
        let trusted = MemFlagsData::trusted();
        let hits = self.field(I64, self.layout.hits);
        let index = self.b.ins().ushr_imm_s(address, i64::from(LINE.ilog2()));
        let index = self.b.ins().band_imm_s(index, LINES as i64 - 1);
        let pair = self.element(hits, index, 3);
        // Both are less than 2 GiB from the start of the table.
        let (loads, stores) = (offset_of!(Hits, loads), offset_of!(Hits, stores));
        let held = if store {
            let line = self.element(hits, index, 2);
            self.b.ins().sload32(trusted, line, stores as i32)
        } else {
            self.b.ins().sload32(trusted, pair, loads as i32)
        };
        // One comparison refuses another line, an address that is no multiple
        // of the size, and one that is not sign-extended.
        let line = self
            .b
            .ins()
            .band_imm_s(address, -i64::from(LINE) | (bytes - 1));
        let hit = self.b.ins().icmp(IntCC::Equal, line, held);
        self.require(hit);
        let delta = self.b.ins().load(I32, trusted, pair, loads as i32 + 4);
        let low = self.b.ins().ireduce(I32, address);
        let place = self.b.ins().iadd(low, delta);
        self.b.ins().uextend(I64, place)
    }

    /// Where a general-purpose register is.
    fn register(&mut self, number: Value) -> Value {
        let file = self.field(I64, self.layout.gpr);
        self.element(file, number, 3)
    }

    /// Where a floating-point register is. Odd ones may be halves of others.
    fn float_register(&mut self, number: Value, double: bool) -> Value {
        let file = self.field(I64, self.layout.fpr);
        let full = self.element(file, number, 3);
        let odd = self.b.ins().band_imm_s(number, 1);
        // The upper half of an even one comes last.
        let back = self.b.ins().imul_imm_s(odd, if double { 8 } else { 4 });
        let half = self.b.ins().isub(full, back);
        let whole = self.field(I8, self.layout.full_fpr);
        self.b.ins().select(whole, full, half)
    }

    /// RDRAM's ninth bits for a halfword: both follow its lowest bit.
    fn hidden(&mut self, value: Value, bytes: i64) -> Value {
        let halves = bytes / 2;
        let mut bits = None;
        for index in 0..halves {
            let bit = self.b.ins().ushr_imm_s(value, 16 * (halves - 1 - index));
            let bit = self.b.ins().band_imm_s(bit, 1);
            let bit = self.b.ins().ishl_imm_s(bit, 8 * index);
            bits = Some(match bits {
                Some(others) => self.b.ins().bor(others, bit),
                None => bit,
            });
        }
        let bits = self.b.ins().imul_imm_s(bits.expect("a halfword"), 3);
        let kind = Type::int(halves as u16 * 8).expect("a power of two");
        if kind == self.b.func.dfg.value_type(bits) {
            bits
        } else {
            self.b.ins().ireduce(kind, bits)
        }
    }

    fn store_to(&mut self, place: Value, value: Value, bytes: i64) {
        let kind = Type::int(bytes as u16 * 8).expect("a power of two");
        let data = if kind == self.b.func.dfg.value_type(value) {
            value
        } else {
            self.b.ins().ireduce(kind, value)
        };
        let data = if bytes == 1 {
            data
        } else {
            self.b.ins().bswap(data)
        };
        let ram = self.field(I64, self.layout.ram);
        let to = self.b.ins().iadd(ram, place);
        // The host may have to note a change.
        let unnoted = self.field(I8, self.layout.changed);
        let (on, compare) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(unnoted, on, &[], compare, &[]);
        self.b.switch_to_block(compare);
        let old = self.load(kind, to);
        let same = self.b.ins().icmp(IntCC::Equal, old, data);
        self.b.ins().brif(same, on, &[], self.slow, &[]);
        self.b.switch_to_block(on);
        self.store(data, to);

        let hidden = self.field(I64, self.layout.hidden);
        let half = self.b.ins().ushr_imm_s(place, 1);
        let to = self.b.ins().iadd(hidden, half);
        let bits = if bytes == 1 {
            // An odd byte sets the lower bit, an even one clears the upper.
            let old = self.load(I8, to);
            let upper = self.b.ins().band_imm_s(old, 2);
            let lower = self.b.ins().band_imm_s(data, 1);
            let odd = self.b.ins().bor(upper, lower);
            let even = self.b.ins().band_imm_s(old, 1);
            let low = self.b.ins().ireduce(I8, place);
            let is_odd = self.b.ins().band_imm_s(low, 1);
            self.b.ins().select(is_odd, odd, even)
        } else {
            self.hidden(value, bytes)
        };
        self.store(bits, to);

        let written = self.field(I64, self.layout.written);
        let word = self.b.ins().ushr_imm_s(place, 18);
        let to = self.element(written, word, 3);
        let old = self.load(I64, to);
        let page = self.b.ins().ushr_imm_s(place, 12);
        let one = self.b.ins().iconst(I64, 1);
        let bit = self.b.ins().ishl(one, page);
        let new = self.b.ins().bor(old, bit);
        self.store(new, to);
    }
}

/// An [`Access`]. Its third argument is that of [`super::Host::access`], and
/// for a load it is never register 0.
fn build(
    opcode: u32,
    layout: &Layout,
    into: &mut ir::Function,
    builder: &mut FunctionBuilderContext,
    convention: CallConv,
    target: TargetFrontendConfig,
) {
    let signature = |parameters: usize| Signature {
        params: vec![AbiParam::new(I64); parameters],
        returns: vec![AbiParam::new(I32)],
        call_conv: convention,
    };
    into.signature = signature(4);
    let mut b = FunctionBuilder::new(into, builder);
    let host = b.import_signature(signature(3));
    let (entry, slow) = (b.create_block(), b.create_block());
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    b.set_cold_block(slow);
    let [state, address, value, helpers] = *b.block_params(entry) else {
        unreachable!()
    };
    hit(&mut b, layout, state, opcode, address, value, slow);
    let done = b.ins().iconst(I32, 1);
    b.ins().return_(&[done]);

    b.switch_to_block(slow);
    let offset = helper::access(opcode) * size_of::<Helper>();
    let trusted = MemFlagsData::trusted();
    let callee = b.ins().load(I64, trusted, helpers, offset as i32);
    let call = b
        .ins()
        .call_indirect(host, callee, &[state, address, value]);
    let done = b.inst_results(call)[0];
    b.ins().return_(&[done]);
    b.seal_all_blocks();
    b.finalize(target);
}

/// Emit the same hit path at either a call site or a shared entry. The
/// caller supplies the unchanged host arguments and handles every refusal.
pub(super) fn hit(
    b: &mut FunctionBuilder<'_>,
    layout: &Layout,
    state: Value,
    opcode: u32,
    address: Value,
    value: Value,
    slow: ir::Block,
) {
    let mut e = Emitter {
        layout,
        b,
        state,
        slow,
    };
    let store = opcode & 8 != 0;
    let bytes = match opcode {
        0x20 | 0x24 | 0x28 => 1,
        0x21 | 0x25 | 0x29 => 2,
        0x35 | 0x37 | 0x3d | 0x3f => 8,
        _ => 4,
    };
    let float = matches!(opcode, 0x31 | 0x35 | 0x39 | 0x3d);
    if float {
        let usable = e.field(I8, layout.cop1);
        e.require(usable);
    }
    let place = e.place(address, bytes, store);
    if store {
        let value = if float {
            let from = e.float_register(value, bytes == 8);
            e.load(if bytes == 8 { I64 } else { I32 }, from)
        } else {
            value
        };
        e.store_to(place, value, bytes);
    } else {
        let ram = e.field(I64, layout.ram);
        let from = e.b.ins().iadd(ram, place);
        let kind = Type::int(bytes as u16 * 8).expect("a power of two");
        let read = e.load(kind, from);
        let read = if bytes == 1 {
            read
        } else {
            e.b.ins().bswap(read)
        };
        if float {
            let to = e.float_register(value, bytes == 8);
            e.store(read, to);
        } else {
            let whole = match opcode {
                0x37 => read,
                0x24 | 0x25 | 0x27 => e.b.ins().uextend(I64, read),
                _ => e.b.ins().sextend(I64, read),
            };
            let to = e.register(value);
            e.store(whole, to);
        }
    }
}
