// SPDX-License-Identifier: GPL-3.0-or-later

//! COP1 computations in the rounding mode that FCSR names, from the host's
//! nearest results. A result is the nearest one or the one next to it, and the
//! side of it on which the exact value lies tells which.
//!
//! Each returns the result, the clocks beyond the first and whether the result
//! is exact. Operands and results that need more than a normal number are
//! refused, as is arithmetic on doubles, which no game seen does much of in
//! such a mode.

use super::*;
use std::cmp::Ordering::{self, Equal, Greater, Less};

type Rounded = Result<(u64, u32, bool), Refused>;

/// Whether the result is the next one above the nearest (`Greater`) or below
/// it. `exact`: how the exact value compares with the nearest one.
fn moves(fcsr: u32, exact: Ordering, negative: bool) -> Ordering {
    match (fcsr & 3, exact) {
        // Toward zero.
        (1, Less) if !negative => Less,
        (1, Greater) if negative => Greater,
        (2, Greater) => Greater,
        (3, Less) => Less,
        _ => Equal,
    }
}

fn single(fcsr: u32, nearest: f32, exact: Ordering, clocks: u32) -> Rounded {
    let result = match moves(fcsr, exact, nearest < 0.0) {
        Less => nearest.next_down(),
        Equal => nearest,
        Greater => nearest.next_up(),
    };
    require(exact == Equal || inside32(nearest.to_bits()) && inside32(result.to_bits()))?;
    Ok((result.to_bits().into(), clocks, exact == Equal))
}

fn order(exact: f64, nearest: f64) -> Result<Ordering, Refused> {
    exact.partial_cmp(&nearest).ok_or(Refused)
}

/// ADD.S, SUB.S, MUL.S and DIV.S.
pub(super) fn arithmetic(fcsr: u32, function: u32, a: u32, b: u32) -> Rounded {
    let (bits, clocks) = single_arithmetic(function, a, b)?;
    let nearest = f32::from_bits(bits);
    let (x, y) = (f64::from(f32::from_bits(a)), f64::from(f32::from_bits(b)));
    let r = f64::from(nearest);
    let exact = match function {
        0 | 1 => {
            // An exact sum of zero is negative in the mode toward negative.
            require(nearest != 0.0 || fcsr & 3 != 3)?;
            let y = if function == 0 { y } else { -y };
            let (large, small) = if x.abs() < y.abs() { (y, x) } else { (x, y) };
            let sum = large + small;
            // What the sum lacks, which is a double.
            order(sum, r)?.then(order(small - (sum - large), 0.0)?)
        }
        // The product of two singles is a double.
        2 => order(x * y, r)?,
        _ => {
            let order = order(x, r * y)?;
            if y < 0.0 { order.reverse() } else { order }
        }
    };
    single(fcsr, nearest, exact, clocks)
}

/// SQRT, ABS, NEG and the conversions of a single.
pub(super) fn from_single(fcsr: u32, function: u32, a: u32) -> Rounded {
    if matches!(function, 0x08..=0x0f | 0x24 | 0x25) {
        require(ordinary32(a))?;
        return to_fixed(fcsr, function, f32::from_bits(a).into());
    }
    let (result, clocks) = convert_single(function, a)?;
    if function != 4 {
        return Ok((result, clocks, true));
    }
    let root = f32::from_bits(result as u32);
    let square = f64::from(root) * f64::from(root);
    single(fcsr, root, order(f32::from_bits(a).into(), square)?, clocks)
}

/// ABS, NEG and the conversions of a double.
pub(super) fn from_double(fcsr: u32, function: u32, a: u64) -> Rounded {
    match function {
        0x08..=0x0f | 0x24 | 0x25 => {
            require(ordinary64(a))?;
            to_fixed(fcsr, function, f64::from_bits(a))
        }
        5 | 7 => convert_double(function, a).map(|(result, clocks)| (result, clocks, true)),
        0x20 => {
            let (result, clocks) = convert_double(function, a)?;
            let nearest = f32::from_bits(result as u32);
            let exact = order(f64::from_bits(a), nearest.into())?;
            single(fcsr, nearest, exact, clocks)
        }
        _ => Err(Refused),
    }
}

/// The conversions of a word or doubleword.
pub(super) fn from_integer(fcsr: u32, function: u32, value: i64) -> Rounded {
    let (result, clocks) = convert_integer(function, value)?;
    // Each is an integer below 2^56, so this cast changes none.
    if function == 0x20 {
        let nearest = f32::from_bits(result as u32);
        return single(fcsr, nearest, value.cmp(&(nearest as i64)), clocks);
    }
    let nearest = f64::from_bits(result);
    let exact = value.cmp(&(nearest as i64));
    let result = match moves(fcsr, exact, nearest < 0.0) {
        Less => nearest.next_down(),
        Equal => nearest,
        Greater => nearest.next_up(),
    };
    Ok((result.to_bits(), clocks, exact == Equal))
}

/// CVT takes the mode from FCSR. The others name it in the same order.
fn to_fixed(fcsr: u32, function: u32, x: f64) -> Rounded {
    let (function, long) = match function {
        0x24 => (0x0c | fcsr & 3, false),
        0x25 => (0x08 | fcsr & 3, true),
        _ => (function, function < 0x0c),
    };
    let result = to_integer(function, x)?;
    let value = if long {
        result.cast_signed() as f64
    } else {
        f64::from(result as i32)
    };
    Ok((result, 4, value == x))
}
