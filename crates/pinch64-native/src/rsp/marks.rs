// SPDX-License-Identifier: GPL-3.0-or-later

//! Masks that follow which values depend on a marked input. They live in a
//! second set of banks with the layout of the guest's, and an access there
//! has the address of the guest's own. So the transfers and moves are the
//! ordinary ones on the other banks, and arithmetic only joins masks.

use std::mem::{offset_of, size_of, swap};

use cranelift_codegen::ir::{
    InstBuilder, MemFlagsData, Value,
    condcodes::IntCC,
    types::{I16, I16X8, I32},
};
use cranelift_frontend::{FunctionBuilder, Variable};

use super::vectors::{Vectors, bank, route, row, zero_lanes};
use super::{Emitter, Frame, Frames, Lane, Mark, Slice, Vector, Width};

impl Mark {
    /// The guest register an address starts from, if there is one.
    pub(super) fn validate(self) -> Result<Option<u8>, String> {
        let registers: &[u8] = match self {
            Self::Join {
                output,
                left,
                right,
            } => &[output, left, right],
            Self::Load { output, base, .. } => &[output, base],
            Self::Store { source, base, .. } => &[source, base],
            Self::Transfer(op) => {
                op.validate()?;
                &[op.base]
            }
            Self::ReadVector { output, source } => {
                source.validate()?;
                &[output]
            }
            Self::WriteVector { input, destination } => {
                destination.validate()?;
                &[input]
            }
            Self::ReadControl { output, .. } => &[output],
            Self::Vector { vd, vs, vt, .. } => &[vd, vs, vt],
            Self::Lane { vd, vt, lane, .. } if lane < 8 => &[vd, vt],
            Self::ReadAccumulator { vd, .. } => &[vd],
            Self::Lane { .. } => return Err("invalid RSP mark lane".to_owned()),
        };
        let element = match self {
            Self::Vector { element, .. }
            | Self::Lane { element, .. }
            | Self::ReadAccumulator { element, .. } => element,
            _ => 0,
        };
        if !Vector::SUPPORTED || registers.iter().any(|&r| r >= 32) || element >= 16 {
            return Err("invalid RSP mark".to_owned());
        }
        Ok(match self {
            Self::Load { base, .. } | Self::Store { base, .. } => Some(base),
            Self::Transfer(op) => Some(op.base),
            _ => None,
        })
    }
}

/// The second banks in generated code, and the rows held up to a call.
pub(super) struct Marks {
    /// Address of their [`Frame`].
    frame: Value,
    dmem: Variable,
    vectors: Vectors,
    high: Option<Value>,
}

impl Marks {
    pub(super) fn new(e: &mut Emitter<'_>, frame: Value) -> Self {
        let frame = e
            .builder
            .ins()
            .iadd_imm_s(frame, size_of::<Frame<()>>() as i64);
        let dmem = e.builder.declare_var(e.pointer_type);
        let mut marks = Self {
            frame,
            dmem,
            vectors: Vectors::default(),
            high: None,
        };
        marks.refresh(e);
        marks
    }

    /// The host may have moved the banks.
    pub(super) fn refresh(&mut self, e: &mut Emitter<'_>) {
        let dmem = bank(&mut e.builder, self.frame, offset_of!(Frame<()>, dmem));
        e.builder.def_var(self.dmem, dmem);
    }

    pub(super) fn flush(&mut self, b: &mut FunctionBuilder<'_>) {
        if let Some(high) = self.high.take() {
            let (_, accumulator) = self.vectors.banks(b, self.frame);
            b.ins().store(row(), high, accumulator, 0);
            b.ins().store(row(), high, accumulator, 16);
        }
        self.vectors.flush(b);
    }

    fn scalars(&self, b: &mut FunctionBuilder<'_>) -> Value {
        // The pointer follows both frames.
        let after = offset_of!(Frames<()>, scalars) - size_of::<Frame<()>>();
        bank(b, self.frame, after)
    }

    fn read(&self, b: &mut FunctionBuilder<'_>, register: u8) -> Value {
        if register == 0 {
            return b.ins().iconst(I32, 0);
        }
        let scalars = self.scalars(b);
        b.ins().load(
            I32,
            MemFlagsData::trusted(),
            scalars,
            4 * i32::from(register),
        )
    }

    fn write(&self, b: &mut FunctionBuilder<'_>, register: u8, value: Value) {
        if register != 0 {
            let scalars = self.scalars(b);
            b.ins().store(
                MemFlagsData::trusted(),
                value,
                scalars,
                4 * i32::from(register),
            );
        }
    }

    /// Mark the whole register if `value` has any mark.
    fn write_any(&self, b: &mut FunctionBuilder<'_>, register: u8, value: Value) {
        let any = b.ins().icmp_imm_u(IntCC::NotEqual, value, 0);
        let any = b.ins().uextend(I32, any);
        let mask = b.ins().ineg(any);
        self.write(b, register, mask);
    }

    fn slice(&mut self, b: &mut FunctionBuilder<'_>, high: bool) -> Value {
        let held = if high { self.high } else { self.vectors.low };
        held.unwrap_or_else(|| {
            let (_, accumulator) = self.vectors.banks(b, self.frame);
            let offset = if high { 0 } else { 32 };
            b.ins().load(I16X8, row(), accumulator, offset)
        })
    }

    pub(super) fn emit(&mut self, e: &mut Emitter<'_>, mark: Mark) {
        let frame = self.frame;
        match mark {
            Mark::Join {
                output,
                left,
                right,
            } => {
                let b = &mut e.builder;
                let mut value = self.read(b, left);
                if right != 0 && right != left {
                    let right = self.read(b, right);
                    value = b.ins().bor(value, right);
                }
                self.write(b, output, value);
            }
            Mark::Load {
                output,
                base,
                offset,
                width,
            } => {
                let address = e.address(base, offset);
                swap(&mut e.dmem, &mut self.dmem);
                let value = e.load(address, width);
                swap(&mut e.dmem, &mut self.dmem);
                self.write_any(&mut e.builder, output, value);
            }
            Mark::Store {
                source,
                base,
                offset,
                width,
            } => {
                let address = e.address(base, offset);
                let mut value = self.read(&mut e.builder, source);
                if width != Width::Word {
                    value = e.builder.ins().ireduce(width.integer(), value);
                }
                swap(&mut e.dmem, &mut self.dmem);
                e.store(address, value, width);
                swap(&mut e.dmem, &mut self.dmem);
            }
            Mark::Transfer(op) => {
                let address = e.address(op.base, op.offset);
                swap(&mut e.dmem, &mut self.dmem);
                e.move_row(&mut self.vectors, frame, address, op);
                swap(&mut e.dmem, &mut self.dmem);
            }
            Mark::ReadVector { output, source } => {
                let value = self.vectors.read_scalar(&mut e.builder, frame, source);
                self.write_any(&mut e.builder, output, value);
            }
            Mark::WriteVector { input, destination } => {
                let value = self.read(&mut e.builder, input);
                self.vectors
                    .write_scalar(&mut e.builder, frame, destination, value);
            }
            Mark::ReadControl { output, source } => {
                let value = self.vectors.read_control(&mut e.builder, frame, source);
                self.write_any(&mut e.builder, output, value);
            }
            Mark::ReadAccumulator { vd, element } => {
                let b = &mut e.builder;
                let value = match element {
                    8 | 9 => self.slice(b, true),
                    10 => self.slice(b, false),
                    _ => zero_lanes(b),
                };
                self.vectors.banks(b, frame);
                self.vectors.write(vd, value);
            }
            Mark::Vector {
                vd,
                vs,
                vt,
                element,
                sources,
                accumulator,
                high,
                low,
                output,
            } => {
                let b = &mut e.builder;
                let (rows, _) = self.vectors.banks(b, frame);
                let mut mask = None;
                let mut join = |b: &mut FunctionBuilder<'_>, value| {
                    mask = Some(mask.map_or(value, |mask| b.ins().bor(mask, value)));
                };
                if sources {
                    let left = self.vectors.read(b, rows, vs);
                    join(b, left);
                    let source = self.vectors.read(b, rows, vt);
                    let right = route(b, source, element);
                    join(b, right);
                }
                if accumulator {
                    for high in [true, false] {
                        let value = self.slice(b, high);
                        join(b, value);
                    }
                }
                let mask = mask.unwrap_or_else(|| zero_lanes(b));
                let mut value = |slice| match slice {
                    Slice::Keep => None,
                    Slice::Clear => Some(zero_lanes(b)),
                    Slice::Join => Some(mask),
                };
                self.high = value(high).or(self.high);
                self.vectors.low = value(low).or(self.vectors.low);
                if let Some(value) = value(output) {
                    self.vectors.write(vd, value);
                }
            }
            Mark::Lane {
                kind,
                vd,
                lane,
                vt,
                element,
            } => {
                let b = &mut e.builder;
                let (rows, _) = self.vectors.banks(b, frame);
                let source = self.vectors.read(b, rows, vt);
                let right = route(b, source, element);
                let destination = self.vectors.read(b, rows, vd);
                self.vectors.low = Some(right);
                let value = if kind == Lane::Move {
                    b.ins().extractlane(right, lane)
                } else {
                    let latches = bank(b, frame, offset_of!(Frame<()>, divider));
                    let flags = MemFlagsData::trusted();
                    let input = b.ins().extractlane(source, element & 7);
                    let mut input = b.ins().uextend(I32, input);
                    if kind == Lane::High {
                        b.ins().store(flags, input, latches, 0);
                        input = b.ins().load(I32, flags, latches, 4);
                    } else {
                        if kind == Lane::Double {
                            let pending = b.ins().load(I32, flags, latches, 0);
                            input = b.ins().bor(input, pending);
                        }
                        let none = b.ins().iconst(I32, 0);
                        b.ins().store(flags, none, latches, 0);
                        b.ins().store(flags, input, latches, 4);
                    }
                    b.ins().ireduce(I16, input)
                };
                let value = b.ins().insertlane(destination, value, lane);
                self.vectors.write(vd, value);
            }
        }
    }
}
