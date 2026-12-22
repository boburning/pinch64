// SPDX-License-Identifier: GPL-3.0-or-later

//! Eight-lane vector arithmetic. Keep the top 32 bits of each accumulator
//! together, so the common high product and its signed clamp each operate on
//! two i32x4 values. The low 16 bits form a separate i16x8 value.

use std::mem::offset_of;

use cranelift_codegen::ir::{
    Endianness, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types,
};
use cranelift_frontend::FunctionBuilder;

use super::{Control, Frame, Transfer, TransferKind, VectorByte};

mod clip;

/// Partial products (VMUD and VMAD) and signed fractional products.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductKind {
    /// Signed × signed, doubled. Only VMULF adds the rounding constant.
    F,
    /// Upper half of unsigned × unsigned.
    L,
    /// Signed × unsigned.
    M,
    /// Unsigned × signed.
    N,
    /// Signed × signed, shifted left by 16.
    H,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparison {
    Less,
    Equal,
    NotEqual,
    GreaterOrEqual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Logic {
    And,
    Nand,
    Or,
    Nor,
    Xor,
    Nxor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VectorOp {
    /// VMUD and VMULF replace the accumulator. VMAD and VMACF add to it.
    Product {
        kind: ProductKind,
        accumulate: bool,
    },
    /// VADD and VSUB consume the low VCO bits and clear all of VCO.
    Add,
    Subtract,
    /// VADDC and VSUBC replace VCO and never saturate.
    AddCarry,
    SubtractCarry,
    /// VLT, VEQ, VNE and VGE consume VCO and replace VCC.
    Compare(Comparison),
    /// VCH prepares VCO, VCC and VCE for a following VCL.
    ClipHigh,
    /// VCL consumes those flags and updates at most one VCC bit per lane.
    ClipLow,
    /// VCR uses a one's-complement limit.
    ClipReverse,
    /// VMRG reads low VCC, preserves both halves and clears VCO.
    Merge,
    /// Write the bitwise result to VD and the low accumulator.
    Logic(Logic),
    /// VMOV writes one lane of VD and all eight lanes of the low accumulator.
    Move,
    /// VSAR reads one accumulator slice without changing the accumulator.
    ReadAccumulator,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vector {
    pub op: VectorOp,
    pub vd: u8,
    pub vs: u8,
    pub vt: u8,
    /// Four-bit selector for the lanes of VT.
    pub element: u8,
}

impl Vector {
    // The lowering uses the little-endian lane layout for shuffles and
    // flag packing. Exercise every selector on each baseline ISA.
    pub const SUPPORTED: bool = cfg!(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little")
    ));

    pub(super) fn validate(self) -> Result<(), String> {
        if !Self::SUPPORTED {
            return Err("unsupported RSP vector arithmetic target".to_owned());
        }
        if self.vd >= 32 || self.vs >= 32 || self.vt >= 32 || self.element >= 16 {
            return Err("invalid RSP vector register or element".to_owned());
        }
        Ok(())
    }
}

/// SSA values valid up to the next host call. MFC2 and MTC2 use these
/// same live rows when exchanging bytes with scalar registers.
#[derive(Clone, Default)]
pub(super) struct Vectors {
    /// The flag banks hold lane masks, low half first, instead of packed bits.
    wide: bool,
    pointers: Option<(Value, Value)>,
    registers: [Option<Value>; 32],
    written: [bool; 32],
    upper: Option<[Value; 2]>,
    low: Option<Value>,
    /// Address to write back if an operation has changed VCO. Keep the low and
    /// high flags as lane masks until a call or exit. No masks means clear.
    vco: Option<Value>,
    masks: Option<[Value; 2]>,
    /// A pending write retains the address and the masks in lane order.
    vcc: Option<(Value, [Value; 2])>,
    vce: Option<(Value, Value)>,
}

// Checked offsets span one [u16; 8] or 8 or 16 bytes within DMEM.
// Neither bank guarantees SIMD alignment, even at offset zero.
fn row() -> MemFlagsData {
    MemFlagsData::new().with_notrap()
}

fn bank(b: &mut FunctionBuilder<'_>, frame: Value, offset: usize) -> Value {
    let pointer = b.func.dfg.value_type(frame);
    b.ins()
        .load(pointer, MemFlagsData::trusted(), frame, offset as i32)
}

impl Vectors {
    pub(super) fn with_wide_flags() -> Self {
        Self {
            wide: true,
            ..Self::default()
        }
    }

    fn load_masks(&self, b: &mut FunctionBuilder<'_>, address: Value) -> [Value; 2] {
        if self.wide {
            return [0, 16].map(|at| b.ins().load(types::I16X8, row(), address, at));
        }
        let flags = load_flags(b, address);
        let high = b.ins().ushr_imm_u(flags, 8);
        [lane_mask(b, flags), lane_mask(b, high)]
    }

    fn load_extension(&self, b: &mut FunctionBuilder<'_>, address: Value) -> Value {
        if self.wide {
            return b.ins().load(types::I16X8, row(), address, 0);
        }
        let byte = b.ins().load(types::I8, MemFlagsData::trusted(), address, 0);
        let flags = b.ins().uextend(types::I16, byte);
        lane_mask(b, flags)
    }

    fn store_masks(&self, b: &mut FunctionBuilder<'_>, address: Value, masks: [Value; 2]) {
        if self.wide {
            for (mask, at) in masks.into_iter().zip([0, 16]) {
                b.ins().store(row(), mask, address, at);
            }
        } else {
            let value = pack_flags(b, masks);
            b.ins().store(MemFlagsData::trusted(), value, address, 0);
        }
    }

    /// CTC2, after a flush.
    pub(super) fn write_control(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        destination: Control,
        value: Value,
    ) {
        assert!(self.wide, "only regions write flags");
        let offset = match destination {
            Control::Vco => offset_of!(Frame<()>, vco),
            Control::Vcc => offset_of!(Frame<()>, vcc),
            Control::Vce => offset_of!(Frame<()>, vce),
        };
        let address = bank(b, frame, offset);
        let flags = b.ins().ireduce(types::I16, value);
        let low = lane_mask(b, flags);
        b.ins().store(row(), low, address, 0);
        if destination != Control::Vce {
            let high = b.ins().ushr_imm_u(flags, 8);
            let high = lane_mask(b, high);
            b.ins().store(row(), high, address, 16);
        }
    }

    fn banks(&mut self, b: &mut FunctionBuilder<'_>, frame: Value) -> (Value, Value) {
        *self.pointers.get_or_insert_with(|| {
            (
                bank(b, frame, offset_of!(Frame<()>, vectors)),
                bank(b, frame, offset_of!(Frame<()>, accumulator)),
            )
        })
    }

    fn read(&mut self, b: &mut FunctionBuilder<'_>, vectors: Value, i: u8) -> Value {
        *self.registers[usize::from(i)].get_or_insert_with(|| {
            b.ins()
                .load(types::I16X8, row(), vectors, i32::from(i) * 16)
        })
    }

    fn write(&mut self, i: u8, value: Value) {
        self.registers[usize::from(i)] = Some(value);
        self.written[usize::from(i)] = true;
    }

    /// MFC2 at an odd byte spans two lanes, wrapping from lane 7 to 0.
    pub(super) fn read_scalar(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        source: VectorByte,
    ) -> Value {
        let (vectors, _) = self.banks(b, frame);
        let row = self.read(b, vectors, source.register);
        let lane = source.element / 2;
        let mut value = b.ins().extractlane(row, lane);
        if source.element & 1 != 0 {
            let next = b.ins().extractlane(row, (lane + 1) & 7);
            let high = b.ins().ishl_imm_u(value, 8);
            let low = b.ins().ushr_imm_u(next, 8);
            value = b.ins().bor(high, low);
        }
        b.ins().sextend(types::I32, value)
    }

    /// MTC2 never wraps. At byte 15 only the high byte reaches the vector.
    pub(super) fn write_scalar(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        destination: VectorByte,
        value: Value,
    ) {
        let (vectors, _) = self.banks(b, frame);
        let row = self.read(b, vectors, destination.register);
        let byte = destination.element;
        let half = b.ins().ireduce(types::I16, value);
        let row = if byte & 1 == 0 {
            b.ins().insertlane(row, half, byte / 2)
        } else {
            // In a little-endian lane, guest byte i is host byte i ^ 1.
            let order = MemFlagsData::new().with_endianness(Endianness::Little);
            let bytes = b.ins().bitcast(types::I8X16, order, row);
            let high = b.ins().ushr_imm_u(half, 8);
            let high = b.ins().ireduce(types::I8, high);
            let mut bytes = b.ins().insertlane(bytes, high, byte ^ 1);
            if byte < 15 {
                let low = b.ins().ireduce(types::I8, half);
                bytes = b.ins().insertlane(bytes, low, (byte + 1) ^ 1);
            }
            b.ins().bitcast(types::I16X8, order, bytes)
        };
        self.write(destination.register, row);
    }

    /// LPV and LUV select eight bytes from a 16-byte window starting
    /// at the preceding multiple of eight. Both overwrite the whole VT.
    pub(super) fn packed(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        halves: [Value; 2],
        address: Value,
        op: Transfer,
    ) {
        self.banks(b, frame);
        let [first, next] = halves.map(|p| b.ins().load(types::I64, row(), p, 0));
        let data = b.ins().splat(types::I64X2, first);
        let data = b.ins().insertlane(data, next, 1);
        let order = MemFlagsData::new().with_endianness(Endianness::Little);
        let data = b.ins().bitcast(types::I8X16, order, data);

        // Odd bytes are the high halves of native u16 lanes. Send the
        // low halves outside the table so swizzle fills them with zero.
        let positions: [u8; 16] = std::array::from_fn(|i| {
            if i & 1 == 0 {
                0x80
            } else {
                (i as u8 / 2).wrapping_sub(op.element) & 15
            }
        });
        let positions = b.func.dfg.constants.insert(positions.into_iter().collect());
        let positions = b.ins().vconst(types::I8X16, positions);
        let start = b.ins().band_imm_u(address, 7);
        let start = b.ins().ireduce(types::I8, start);
        let start = b.ins().splat(types::I8X16, start);
        let mut index = b.ins().iadd(positions, start);
        if op.element != 0 {
            // Only nonzero selectors can wrap past byte 15.
            let mask = b.ins().iconst(types::I8, 0x8f);
            let mask = b.ins().splat(types::I8X16, mask);
            index = b.ins().band(index, mask);
        }
        let lanes = b.ins().swizzle(data, index);
        let mut lanes = b.ins().bitcast(types::I16X8, order, lanes);
        if op.kind == TransferKind::Luv {
            lanes = b.ins().ushr_imm_u(lanes, 1);
        }
        self.write(op.vector, lanes);
    }

    /// LQV, LRV and SQV can only touch the aligned DMEM row containing the
    /// effective address. Preserve destination bytes outside the transfer.
    pub(super) fn quad(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        dmem: Value,
        address: Value,
        op: Transfer,
    ) {
        let (vectors, _) = self.banks(b, frame);
        let vt = self.read(b, vectors, op.vector);
        // On the supported little-endian hosts, flipping byte index bit 0
        // converts between guest byte order and the bank's native u16 lanes.
        let order = MemFlagsData::new().with_endianness(Endianness::Little);
        let lanes = b.ins().bitcast(types::I8X16, order, vt);
        let data = b.ins().load(types::I8X16, row(), dmem, 0);
        let start = b.ins().band_imm_u(address, 15);
        let start = b.ins().ireduce(types::I8, start);
        let start = b.ins().splat(types::I8X16, start);
        let positions: [u8; 16] = std::array::from_fn(|i| {
            if op.is_store() {
                i as u8
            } else if op.kind == TransferKind::Lrv {
                // The row starts at vector byte 16 + element - start.
                ((i as u8) ^ 1).wrapping_sub(16 + op.element)
            } else {
                // Keep the prefix before the element outside the row.
                ((i as u8) ^ 1).checked_sub(op.element).unwrap_or(16)
            }
        });
        let positions = b.func.dfg.constants.insert(positions.into_iter().collect());
        let positions = b.ins().vconst(types::I8X16, positions);
        let constant = |b: &mut FunctionBuilder<'_>, n| {
            let byte = b.ins().iconst(types::I8, n);
            b.ins().splat(types::I8X16, byte)
        };
        if op.is_store() {
            // Negative offsets (at most 15 bytes back) keep the old DMEM.
            // Nonnegative offsets wrap in VT after adding the element.
            let delta = b.ins().isub(positions, start);
            let zero = constant(b, 0);
            let keep = b.ins().icmp(IntCC::SignedLessThan, delta, zero);
            let index = if op.element == 0 {
                delta
            } else {
                let element = constant(b, i64::from(op.element));
                let index = b.ins().iadd(delta, element);
                let mask = constant(b, 15);
                b.ins().band(index, mask)
            };
            let swap = constant(b, 1);
            let index = b.ins().bxor(index, swap);
            let source = b.ins().swizzle(lanes, index);
            let value = b.ins().bitselect(keep, data, source);
            b.ins().store(row(), value, dmem, 0);
        } else {
            // LRV indices are in -31..=14, LQV indices in 0..=31.
            // Only one end of the row needs a check for each load.
            let index = b.ins().iadd(positions, start);
            let (condition, limit) = if op.kind == TransferKind::Lrv {
                (IntCC::SignedGreaterThanOrEqual, 0)
            } else {
                (IntCC::SignedLessThan, 16)
            };
            let bound = constant(b, limit);
            let write = b.ins().icmp(condition, index, bound);
            let source = b.ins().swizzle(data, index);
            let value = b.ins().bitselect(write, source, lanes);
            let value = b.ins().bitcast(types::I16X8, order, value);
            self.write(op.vector, value);
        }
    }

    /// CFC2 observes flags without consuming them. VCO and VCC sign
    /// extend bit 15, whereas VCE has no upper byte.
    pub(super) fn read_control(
        &self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        source: Control,
    ) -> Value {
        let flags = match source {
            Control::Vco => match self.vco {
                Some(_) => self.packed_vco(b),
                None => {
                    let address = bank(b, frame, offset_of!(Frame<()>, vco));
                    self.load_packed(b, address)
                }
            },
            Control::Vcc => match self.vcc {
                Some((_, masks)) => pack_flags(b, masks),
                None => {
                    let address = bank(b, frame, offset_of!(Frame<()>, vcc));
                    self.load_packed(b, address)
                }
            },
            Control::Vce => {
                let byte = match self.vce {
                    Some((_, mask)) => b.ins().vhigh_bits(types::I8, mask),
                    None => {
                        let address = bank(b, frame, offset_of!(Frame<()>, vce));
                        if self.wide {
                            let mask = self.load_extension(b, address);
                            b.ins().vhigh_bits(types::I8, mask)
                        } else {
                            b.ins().load(types::I8, MemFlagsData::trusted(), address, 0)
                        }
                    }
                };
                return b.ins().uextend(types::I32, byte);
            }
        };
        b.ins().sextend(types::I32, flags)
    }

    fn load_packed(&self, b: &mut FunctionBuilder<'_>, address: Value) -> Value {
        if self.wide {
            let masks = self.load_masks(b, address);
            pack_flags(b, masks)
        } else {
            load_flags(b, address)
        }
    }

    fn packed_vco(&self, b: &mut FunctionBuilder<'_>) -> Value {
        match self.masks {
            Some(masks) => pack_flags(b, masks),
            None => b.ins().iconst(types::I16, 0),
        }
    }

    /// Consume the last producer once. Only the first consumer in a run
    /// of arithmetic can need the packed flags from the core.
    fn take_vco(&mut self, b: &mut FunctionBuilder<'_>, frame: Value) -> Option<[Value; 2]> {
        if self.vco.is_some() {
            return self.masks.take();
        }
        let address = bank(b, frame, offset_of!(Frame<()>, vco));
        self.vco = Some(address);
        Some(self.load_masks(b, address))
    }

    pub(super) fn emit(&mut self, b: &mut FunctionBuilder<'_>, frame: Value, vector: Vector) {
        let (vectors, acc) = self.banks(b, frame);
        // Both sources precede the write, including VD == VT on a shuffle.
        let left = self.read(b, vectors, vector.vs);
        let right = self.read(b, vectors, vector.vt);
        let right = route(b, right, vector.element);
        let vco_address = |b: &mut FunctionBuilder<'_>| bank(b, frame, offset_of!(Frame<()>, vco));
        let vcc_address = |b: &mut FunctionBuilder<'_>| bank(b, frame, offset_of!(Frame<()>, vcc));
        let output = match vector.op {
            VectorOp::Product { kind, accumulate } => {
                self.product(b, acc, left, right, kind, accumulate)
            }
            VectorOp::Add | VectorOp::Subtract => {
                let carry = self.take_vco(b, frame).map(|[low, _]| low);
                let (low, result) = sum(b, left, right, carry, vector.op == VectorOp::Subtract);
                self.low = Some(low);
                result
            }
            VectorOp::AddCarry | VectorOp::SubtractCarry => {
                self.vco.get_or_insert_with(|| vco_address(b));
                let (result, low, high) = if vector.op == VectorOp::AddCarry {
                    let sum = b.ins().iadd(left, right);
                    let carry = b.ins().icmp(IntCC::UnsignedLessThan, sum, left);
                    (sum, carry, zero_lanes(b))
                } else {
                    let difference = b.ins().isub(left, right);
                    let borrow = b.ins().icmp(IntCC::UnsignedLessThan, left, right);
                    let nonzero = b.ins().icmp(IntCC::NotEqual, left, right);
                    (difference, borrow, nonzero)
                };
                self.masks = Some([low, high]);
                self.low = Some(result);
                result
            }
            VectorOp::Compare(kind) => {
                let masks = self.take_vco(b, frame);
                let (result, mask) = compare(b, left, right, masks, kind);
                let address = self
                    .vcc
                    .map_or_else(|| vcc_address(b), |(address, _)| address);
                self.vcc = Some((address, [mask, zero_lanes(b)]));
                self.low = Some(result);
                result
            }
            VectorOp::ClipHigh | VectorOp::ClipReverse => {
                let result =
                    self.clip_signed(b, frame, left, right, vector.op == VectorOp::ClipHigh);
                self.low = Some(result);
                result
            }
            VectorOp::ClipLow => {
                let result = self.clip_low(b, frame, left, right);
                self.low = Some(result);
                result
            }
            VectorOp::Merge => {
                let mask = match self.vcc {
                    Some((_, [mask, _])) => mask,
                    None => {
                        let address = vcc_address(b);
                        self.load_masks(b, address)[0]
                    }
                };
                self.vco.get_or_insert_with(|| vco_address(b));
                self.masks = None;
                let result = b.ins().bitselect(mask, left, right);
                self.low = Some(result);
                result
            }
            VectorOp::Logic(kind) => {
                let value = match kind {
                    Logic::And | Logic::Nand => b.ins().band(left, right),
                    Logic::Or | Logic::Nor => b.ins().bor(left, right),
                    Logic::Xor | Logic::Nxor => b.ins().bxor(left, right),
                };
                let result = match kind {
                    Logic::And | Logic::Or | Logic::Xor => value,
                    Logic::Nand | Logic::Nor | Logic::Nxor => b.ins().bnot(value),
                };
                self.low = Some(result);
                result
            }
            VectorOp::Move => {
                let lane = vector.vs & 7;
                let destination = self.read(b, vectors, vector.vd);
                let value = b.ins().extractlane(right, lane);
                self.low = Some(right);
                b.ins().insertlane(destination, value, lane)
            }
            VectorOp::ReadAccumulator => self.read_accumulator(b, acc, vector.element),
        };
        self.write(vector.vd, output);
    }

    fn read_accumulator(&self, b: &mut FunctionBuilder<'_>, acc: Value, element: u8) -> Value {
        // A product can leave the top two slices in widened lanes while
        // a later operation replaces only the low slice (or vice versa).
        let pending = match element {
            8 => self.upper.map(|upper| high_bits(b, upper)),
            9 => self.upper.map(|upper| low_bits(b, upper)),
            10 => self.low,
            _ => {
                let zero = b.ins().iconst(types::I16, 0);
                return b.ins().splat(types::I16X8, zero);
            }
        };
        pending.unwrap_or_else(|| {
            b.ins()
                .load(types::I16X8, row(), acc, 16 * i32::from(element - 8))
        })
    }

    fn product(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        acc: Value,
        left: Value,
        right: Value,
        kind: ProductKind,
        accumulate: bool,
    ) -> Value {
        use ProductKind::*;
        let old_low = if accumulate && kind != H {
            Some(
                self.low
                    .unwrap_or_else(|| b.ins().load(types::I16X8, row(), acc, 32)),
            )
        } else {
            None
        };
        let mut upper = std::array::from_fn(|half| {
            let a = widen(b, left, half, matches!(kind, M | H | F));
            let c = widen(b, right, half, matches!(kind, N | H | F));
            let product = b.ins().imul(a, c);
            if kind == L {
                b.ins().ushr_imm_u(product, 16)
            } else {
                product
            }
        });
        let products = upper;
        if kind == F {
            let add_low = old_low.unwrap_or_else(|| {
                let round = b.ins().iconst(types::I16, 0x8000);
                b.ins().splat(types::I16X8, round)
            });
            // Only the low slice wraps when doubling. In particular,
            // 2 * (-32768)^2 must stay positive in the upper slices.
            let product = b.ins().imul(left, right);
            let doubled = b.ins().iadd(product, product);
            self.low = Some(b.ins().iadd(doubled, add_low));
            // For signed product p and unsigned low addend a,
            // floor((2*p + a) / 65536) = (p + (a >> 1)) >> 15.
            // This signed sum fits i32. The discarded bit only affects LO.
            let half_low = b.ins().ushr_imm_u(add_low, 1);
            for (half, part) in upper.iter_mut().enumerate() {
                let addend = widen(b, half_low, half, false);
                let sum = b.ins().iadd(*part, addend);
                *part = b.ins().sshr_imm_u(sum, 15);
            }
        } else if kind == H {
            // VMADH leaves the low slice alone, even if it hasn't been loaded.
            if !accumulate {
                let zero = b.ins().iconst(types::I16, 0);
                self.low = Some(b.ins().splat(types::I16X8, zero));
            }
        } else {
            // A mixed product plus a zero-extended low slice still fits i32:
            // -32768*65535 .. 32767*65535+65535. Arithmetic shift includes
            // both the carry from the low slice and the product sign.
            if let Some(low) = old_low {
                for (half, part) in upper.iter_mut().enumerate() {
                    let addend = widen(b, low, half, false);
                    *part = b.ins().iadd(*part, addend);
                }
            }
            // The low halves again, with fewer steps than narrowing `upper`.
            let low = if kind == L {
                b.ins().unarrow(products[0], products[1])
            } else {
                b.ins().imul(left, right)
            };
            self.low = Some(old_low.map_or(low, |old| b.ins().iadd(low, old)));
            upper = upper.map(|x| b.ins().sshr_imm_u(x, 16));
        }
        if accumulate {
            let old = self.upper.unwrap_or_else(|| load_upper(b, acc));
            // The upper 32 bits wrap, including at the 48-bit sign boundary.
            upper = std::array::from_fn(|i| b.ins().iadd(upper[i], old[i]));
        }
        self.upper = Some(upper);
        match kind {
            M | H | F => b.ins().snarrow(upper[0], upper[1]),
            L | N => {
                let low = self.low.expect("low product");
                if accumulate {
                    clamp_low(b, upper, low)
                } else {
                    low
                }
            }
        }
    }

    /// `bytes` bytes from the element of `op`, first lane lowest, read as
    /// lanes of `lane` bytes.
    pub(super) fn lanes(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        op: Transfer,
        bytes: u8,
        lane: u8,
    ) -> Value {
        let (vectors, _) = self.banks(b, frame);
        let row = self.read(b, vectors, op.vector);
        let order = MemFlagsData::new().with_endianness(Endianness::Little);
        let (integer, whole) = (integer(lane), integer(bytes));
        let row = b
            .ins()
            .bitcast(integer.by(16 / u32::from(lane)).expect("a row"), order, row);
        let mut value = None;
        for part in 0..bytes / lane {
            let next = b.ins().extractlane(row, op.element / lane + part);
            let next = if lane == bytes {
                next
            } else {
                let next = b.ins().uextend(whole, next);
                b.ins().ishl_imm_u(next, i64::from(part * lane) * 8)
            };
            value = Some(value.map_or(next, |value| b.ins().bor(value, next)));
        }
        value.expect("at least one lane")
    }

    /// The reverse of `lanes`. Other bytes of the row stay.
    pub(super) fn set_lanes(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        op: Transfer,
        bytes: u8,
        lane: u8,
        value: Value,
    ) {
        let (vectors, _) = self.banks(b, frame);
        let row = self.read(b, vectors, op.vector);
        let order = MemFlagsData::new().with_endianness(Endianness::Little);
        let integer = integer(lane);
        let mut row = b
            .ins()
            .bitcast(integer.by(16 / u32::from(lane)).expect("a row"), order, row);
        for part in 0..bytes / lane {
            let next = if lane == bytes {
                value
            } else {
                let next = b.ins().ushr_imm_u(value, i64::from(part * lane) * 8);
                b.ins().ireduce(integer, next)
            };
            row = b.ins().insertlane(row, next, op.element / lane + part);
        }
        let row = b.ins().bitcast(types::I16X8, order, row);
        self.write(op.vector, row);
    }

    /// A short transfer observes one register. A partial load must preserve
    /// its untouched bytes, and later operands must read the new row.
    pub(super) fn before_transfer(&mut self, b: &mut FunctionBuilder<'_>, vector: u8, store: bool) {
        let i = usize::from(vector);
        if let Some((vectors, _)) = self.pointers {
            self.publish(b, vectors, i);
            if !store {
                self.registers[i] = None;
            }
        }
    }

    fn publish(&mut self, b: &mut FunctionBuilder<'_>, vectors: Value, i: usize) {
        if self.written[i] {
            let value = self.registers[i].expect("written vector");
            b.ins().store(row(), value, vectors, (i * 16) as i32);
            self.written[i] = false;
        }
    }

    /// Store every visible result and discard even clean reads and addresses.
    pub(super) fn flush(&mut self, b: &mut FunctionBuilder<'_>) {
        let Some((vectors, acc)) = self.pointers else {
            return;
        };
        if let Some(address) = self.vco {
            if self.wide {
                let masks = self.masks.unwrap_or_else(|| [zero_lanes(b); 2]);
                self.store_masks(b, address, masks);
            } else {
                let value = self.packed_vco(b);
                b.ins().store(MemFlagsData::trusted(), value, address, 0);
            }
        }
        if let Some((address, masks)) = self.vcc {
            self.store_masks(b, address, masks);
        }
        if let Some((address, mask)) = self.vce {
            if self.wide {
                b.ins().store(row(), mask, address, 0);
            } else {
                let byte = b.ins().vhigh_bits(types::I8, mask);
                b.ins().store(MemFlagsData::trusted(), byte, address, 0);
            }
        }
        if let Some(upper) = self.upper {
            let high = high_bits(b, upper);
            let middle = low_bits(b, upper);
            b.ins().store(row(), high, acc, 0);
            b.ins().store(row(), middle, acc, 16);
        }
        if let Some(low) = self.low {
            b.ins().store(row(), low, acc, 32);
        }
        for i in 0..self.written.len() {
            self.publish(b, vectors, i);
        }
        *self = Self {
            wide: self.wide,
            ..Self::default()
        };
    }
}

fn integer(bytes: u8) -> types::Type {
    types::Type::int_with_byte_size(bytes.into()).expect("a power of two")
}

fn zero_lanes(b: &mut FunctionBuilder<'_>) -> Value {
    let zero = b.ins().iconst(types::I16, 0);
    b.ins().splat(types::I16X8, zero)
}

fn pack_flags(b: &mut FunctionBuilder<'_>, [low, high]: [Value; 2]) -> Value {
    // Each 0 or -1 narrows exactly. Byte i supplies bit i.
    let flags = b.ins().snarrow(low, high);
    b.ins().vhigh_bits(types::I16, flags)
}

fn load_flags(b: &mut FunctionBuilder<'_>, address: Value) -> Value {
    b.ins()
        .load(types::I16, MemFlagsData::trusted(), address, 0)
}

/// A set low bit becomes -1 in its own lane. Ignore bits 8..15.
fn lane_mask(b: &mut FunctionBuilder<'_>, flags: Value) -> Value {
    let flags = b.ins().splat(types::I16X8, flags);
    let bits = (0..8).flat_map(|i| (1u16 << i).to_le_bytes()).collect();
    let bits = b.func.dfg.constants.insert(bits);
    let mask = b.ins().vconst(types::I16X8, bits);
    let selected = b.ins().band(flags, mask);
    let zero = zero_lanes(b);
    b.ins().icmp(IntCC::NotEqual, selected, zero)
}

/// Ties can change VCC but never the selected value. VLT and VGE thus
/// return signed min and max. VEQ takes VT on a mismatch, VNE takes VS.
fn compare(
    b: &mut FunctionBuilder<'_>,
    left: Value,
    right: Value,
    masks: Option<[Value; 2]>,
    kind: Comparison,
) -> (Value, Value) {
    use Comparison::*;
    let equal = b.ins().icmp(IntCC::Equal, left, right);
    match kind {
        Less | GreaterOrEqual => {
            let mut less = b.ins().icmp(IntCC::SignedLessThan, left, right);
            if let Some([low, high]) = masks {
                let both = b.ins().band(low, high);
                let tie = b.ins().band(equal, both);
                less = b.ins().bor(less, tie);
            }
            if kind == Less {
                (b.ins().smin(left, right), less)
            } else {
                (b.ins().smax(left, right), b.ins().bnot(less))
            }
        }
        Equal | NotEqual => {
            let match_mask = match masks {
                Some([_, high]) => b.ins().band_not(equal, high),
                None => equal,
            };
            if kind == Equal {
                (right, match_mask)
            } else {
                (left, b.ins().bnot(match_mask))
            }
        }
    }
}

/// Return the wrapping low accumulator slice and the signed, clamped VD.
/// Only saturate once. In a lane with carry, a + b + 1 = a - (!b)
/// and a - b - 1 = a + (!b), even at the signed endpoints.
fn sum(
    b: &mut FunctionBuilder<'_>,
    left: Value,
    right: Value,
    carry: Option<Value>,
    subtract: bool,
) -> (Value, Value) {
    let (raw, plain) = if subtract {
        (b.ins().isub(left, right), b.ins().ssub_sat(left, right))
    } else {
        (b.ins().iadd(left, right), b.ins().sadd_sat(left, right))
    };
    let Some(mask) = carry else {
        return (raw, plain);
    };
    let complement = b.ins().bnot(right);
    let (low, carried) = if subtract {
        (b.ins().iadd(raw, mask), b.ins().sadd_sat(left, complement))
    } else {
        (b.ins().isub(raw, mask), b.ins().ssub_sat(left, complement))
    };
    (low, b.ins().bitselect(mask, carried, plain))
}

fn route(b: &mut FunctionBuilder<'_>, vt: Value, element: u8) -> Value {
    if element < 2 {
        return vt;
    }
    let order = MemFlagsData::new().with_endianness(Endianness::Little);
    let mut result = b.ins().bitcast(types::I8X16, order, vt);
    let mut shuffle = |source: &dyn Fn(u8) -> u8| {
        let bytes: [u8; 16] = std::array::from_fn(|i| source(i as u8));
        let bytes = b.func.dfg.immediates.push(bytes.to_vec().into());
        result = b.ins().shuffle(result, result, bytes);
    };
    // A general byte permutation can request an unavailable libcall on
    // machines without SSSE3. So shuffle within one half at a time, for which
    // Cranelift can use SSE2's PSHUFLW and PSHUFHW, and whole words with
    // PSHUFD. A trip through a scalar register would take longer.
    if element >= 8 {
        let (half, lane) = (element >> 2 & 1, element & 3);
        shuffle(&|i| {
            if i / 8 == half {
                half * 8 + lane * 2 + i % 2
            } else {
                i
            }
        });
        shuffle(&|i| half * 8 + i % 4);
    } else {
        // Preserve the byte within the lane. Replace the lane index
        // within each pair (2..3) or each group of four (4..7).
        let mask = if element < 4 { 1 } else { 3 };
        for half in 0..2 {
            shuffle(&|i| {
                if i / 8 == half {
                    (i & !(mask << 1)) | ((element & mask) << 1)
                } else {
                    i
                }
            });
        }
    }
    b.ins().bitcast(types::I16X8, order, result)
}

fn widen(b: &mut FunctionBuilder<'_>, lanes: Value, half: usize, signed: bool) -> Value {
    match (half, signed) {
        (0, true) => b.ins().swiden_low(lanes),
        (0, false) => b.ins().uwiden_low(lanes),
        (_, true) => b.ins().swiden_high(lanes),
        (_, false) => b.ins().uwiden_high(lanes),
    }
}

fn load_upper(b: &mut FunctionBuilder<'_>, acc: Value) -> [Value; 2] {
    let high = b.ins().load(types::I16X8, row(), acc, 0);
    let middle = b.ins().load(types::I16X8, row(), acc, 16);
    std::array::from_fn(|half| {
        let high = widen(b, high, half, false);
        let middle = widen(b, middle, half, false);
        let high = b.ins().ishl_imm_u(high, 16);
        b.ins().bor(high, middle)
    })
}

/// Sign extend first to make a saturating narrow just truncate.
fn sign_extend_low(b: &mut FunctionBuilder<'_>, value: Value) -> Value {
    let shifted = b.ins().ishl_imm_u(value, 16);
    b.ins().sshr_imm_u(shifted, 16)
}

fn high_bits(b: &mut FunctionBuilder<'_>, words: [Value; 2]) -> Value {
    let [lo, hi] = words.map(|x| b.ins().sshr_imm_u(x, 16));
    b.ins().snarrow(lo, hi)
}

fn low_bits(b: &mut FunctionBuilder<'_>, words: [Value; 2]) -> Value {
    let [lo, hi] = words.map(|x| sign_extend_low(b, x));
    b.ins().snarrow(lo, hi)
}

/// VMADL/N return the low slice if high sign extends middle, otherwise
/// zero on negative overflow or 0xffff on positive overflow.
fn clamp_low(b: &mut FunctionBuilder<'_>, upper: [Value; 2], low: Value) -> Value {
    let fits = upper.map(|x| {
        let signed = sign_extend_low(b, x);
        b.ins().icmp(IntCC::Equal, x, signed)
    });
    let fits = b.ins().snarrow(fits[0], fits[1]);
    let clamped = b.ins().snarrow(upper[0], upper[1]);
    let negative = b.ins().sshr_imm_u(clamped, 15);
    let saturated = b.ins().bnot(negative);
    b.ins().bitselect(fits, low, saturated)
}
