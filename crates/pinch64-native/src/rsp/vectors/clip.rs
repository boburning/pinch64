// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP clipping. A set flag is an all-ones lane. VCH can pass all five
//! masks straight to VCL, which updates at most one VCC bit per lane.

use std::mem::offset_of;

use cranelift_codegen::ir::{InstBuilder, MemFlagsData, Value, condcodes::IntCC, types};
use cranelift_frontend::FunctionBuilder;

use super::{Frame, Vectors, bank, lane_mask, load_flags, zero_lanes};

impl Vectors {
    pub(super) fn clip_signed(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        left: Value,
        right: Value,
        high_precision: bool,
    ) -> Value {
        let zero = zero_lanes(b);
        let signs = b.ins().bxor(left, right);
        let opposite = b.ins().icmp(IntCC::SignedLessThan, signs, zero);
        let negative = b.ins().icmp(IntCC::SignedLessThan, right, zero);

        // Equal signs compare a - b. For opposite signs VCH compares
        // a + b and VCR compares a - !b = a + b + 1. Both fit in i16.
        // The limit itself can wrap on negation of -32768.
        let mut limit = b.ins().bxor(right, opposite);
        if high_precision {
            limit = b.ins().isub(limit, opposite);
        }
        let delta = b.ins().isub(left, limit);
        let le = b.ins().icmp(IntCC::SignedLessThanOrEqual, delta, zero);
        let ge = b.ins().icmp(IntCC::SignedGreaterThanOrEqual, delta, zero);
        let low = b.ins().bitselect(opposite, le, negative);
        let high = b.ins().bitselect(opposite, negative, ge);

        let vcc = bank(b, frame, offset_of!(Frame<()>, vcc));
        let vce = bank(b, frame, offset_of!(Frame<()>, vce));
        self.vcc = Some((vcc, [low, high]));
        self.vco = Some(bank(b, frame, offset_of!(Frame<()>, vco)));
        if high_precision {
            // Opposite is -1 exactly where a sum of -1 extends equality.
            let equal = b.ins().icmp(IntCC::Equal, delta, opposite);
            let extension = b.ins().band(equal, opposite);
            let different = b.ins().icmp(IntCC::NotEqual, delta, zero);
            let different = b.ins().band_not(different, extension);
            self.vce = Some((vce, extension));
            self.masks = Some([opposite, different]);
        } else {
            self.vce = Some((vce, zero));
            self.masks = None;
        }
        let accept = b.ins().bitselect(opposite, le, ge);
        b.ins().bitselect(accept, limit, left)
    }

    pub(super) fn clip_low(
        &mut self,
        b: &mut FunctionBuilder<'_>,
        frame: Value,
        left: Value,
        right: Value,
    ) -> Value {
        let (vcc, [old_low, old_high]) = self.vcc.unwrap_or_else(|| {
            let address = bank(b, frame, offset_of!(Frame<()>, vcc));
            let value = load_flags(b, address);
            let high = b.ins().ushr_imm_u(value, 8);
            (address, [lane_mask(b, value), lane_mask(b, high)])
        });
        let zero = zero_lanes(b);
        let [opposite, keep] = self.take_vco(b, frame).unwrap_or([zero; 2]);
        let (vce, extension) = self.vce.unwrap_or_else(|| {
            let address = bank(b, frame, offset_of!(Frame<()>, vce));
            let byte = b.ins().load(types::I8, MemFlagsData::trusted(), address, 0);
            let flags = b.ins().uextend(types::I16, byte);
            (address, lane_mask(b, flags))
        });

        // With extension, accept unsigned sums up to and including 65536.
        // Without it, accept only zero. For 65536 the low half is zero
        // and there is a carry.
        let sum = b.ins().iadd(left, right);
        let wrapped_zero = b.ins().icmp(IntCC::Equal, sum, zero);
        let fits = b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, sum, left);
        let exact = b.ins().band(wrapped_zero, fits);
        let extended = b.ins().bor(wrapped_zero, fits);
        let le = b.ins().bitselect(extension, extended, exact);
        let ge = b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, left, right);
        let change_low = b.ins().band_not(opposite, keep);
        let keep_high = b.ins().bor(opposite, keep);
        let low = b.ins().bitselect(change_low, le, old_low);
        let high = b.ins().bitselect(keep_high, old_high, ge);
        self.vcc = Some((vcc, [low, high]));
        self.vce = Some((vce, zero));

        let accept = b.ins().bitselect(opposite, low, high);
        let negative = b.ins().isub(zero, right);
        let limit = b.ins().bitselect(opposite, negative, right);
        b.ins().bitselect(accept, limit, left)
    }
}
