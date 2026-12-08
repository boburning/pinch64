// SPDX-License-Identifier: GPL-3.0-or-later

/// A lowered VR4300 instruction with one possible GPR write and no bus effects.
pub(crate) struct IntegerOp {
    output: usize,
    input: usize,
    expression: Expression,
}

enum Expression {
    Constant(u64),
    Input,
    SignedLessThan(i64),
    UnsignedLessThan(u64),
    And(u64),
    Or(u64),
    Xor(u64),
}

impl Expression {
    fn evaluate(&self, input: u64) -> u64 {
        match *self {
            Self::Constant(value) => value,
            Self::Input => input,
            Self::SignedLessThan(limit) => u64::from((input as i64) < limit),
            Self::UnsignedLessThan(limit) => u64::from(input < limit),
            Self::And(mask) => input & mask,
            Self::Or(mask) => input | mask,
            Self::Xor(mask) => input ^ mask,
        }
    }
}

impl IntegerOp {
    pub(crate) fn lower(word: u32) -> Option<Self> {
        let input = ((word >> 21) & 31) as usize;
        let output = ((word >> 16) & 31) as usize;
        let immediate = word as u16;
        let signed = i64::from(immediate as i16);
        let unsigned = u64::from(immediate);
        let expression = match word >> 26 {
            0x0a => Expression::SignedLessThan(signed),
            0x0b => Expression::UnsignedLessThan(signed as u64),
            0x0c => Expression::And(unsigned),
            0x0d => Expression::Or(unsigned),
            0x0e => Expression::Xor(unsigned),
            0x0f if input == 0 => Expression::Constant((i64::from(immediate as i16) << 16) as u64),
            _ => return None,
        };
        let expression = match expression {
            _ if input == 0 => Expression::Constant(expression.evaluate(0)),
            Expression::And(0) => Expression::Constant(0),
            Expression::Or(0) | Expression::Xor(0) => Expression::Input,
            expression => expression,
        };
        Some(Self {
            output,
            input,
            expression,
        })
    }

    pub(crate) fn write(self, registers: &mut [u64; 32]) {
        if self.output != 0 {
            registers[self.output] = self.expression.evaluate(registers[self.input]);
        }
    }
}
