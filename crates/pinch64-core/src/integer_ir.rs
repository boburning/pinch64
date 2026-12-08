// SPDX-License-Identifier: GPL-3.0-or-later

/// A lowered VR4300 instruction with one possible GPR write and no bus effects.
pub(crate) struct IntegerOp {
    output: usize,
    expression: Expression,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Operand {
    Constant(u64),
    Register(usize),
}

impl Operand {
    fn register(index: usize) -> Self {
        if index == 0 {
            Self::Constant(0)
        } else {
            Self::Register(index)
        }
    }

    fn evaluate(self, registers: &[u64; 32]) -> u64 {
        match self {
            Self::Constant(value) => value,
            Self::Register(index) => registers[index],
        }
    }
}

#[derive(Clone, Copy)]
enum Binary {
    SignedLessThan,
    UnsignedLessThan,
    And,
    Or,
    Xor,
    Nor,
    WordAdd,
    WordSubtract,
}

impl Binary {
    fn evaluate(self, left: u64, right: u64) -> u64 {
        match self {
            Self::SignedLessThan => u64::from((left as i64) < (right as i64)),
            Self::UnsignedLessThan => u64::from(left < right),
            Self::And => left & right,
            Self::Or => left | right,
            Self::Xor => left ^ right,
            Self::Nor => !(left | right),
            Self::WordAdd => (left as i32).wrapping_add(right as i32) as i64 as u64,
            Self::WordSubtract => (left as i32).wrapping_sub(right as i32) as i64 as u64,
        }
    }
}

enum Expression {
    Value(Operand),
    Binary(Binary, Operand, Operand),
}

impl Expression {
    fn simplify(operation: Binary, left: Operand, right: Operand) -> Self {
        use Binary::{And, Or, SignedLessThan, UnsignedLessThan, Xor};
        use Operand::Constant;
        match (operation, left, right) {
            (_, Constant(left), Constant(right)) => {
                Self::Value(Constant(operation.evaluate(left, right)))
            }
            (And, Constant(0), _) | (And, _, Constant(0)) => Self::Value(Constant(0)),
            (Or | Xor, Constant(0), input) | (Or | Xor, input, Constant(0)) => Self::Value(input),
            (And | Or, left, right) if left == right => Self::Value(left),
            (Xor | SignedLessThan | UnsignedLessThan, left, right) if left == right => {
                Self::Value(Constant(0))
            }
            _ => Self::Binary(operation, left, right),
        }
    }

    fn evaluate(self, registers: &[u64; 32]) -> u64 {
        match self {
            Self::Value(operand) => operand.evaluate(registers),
            Self::Binary(operation, left, right) => {
                operation.evaluate(left.evaluate(registers), right.evaluate(registers))
            }
        }
    }
}

impl IntegerOp {
    pub(crate) fn lower(word: u32, has_cop0: bool) -> Option<Self> {
        let rs = ((word >> 21) & 31) as usize;
        let rt = ((word >> 16) & 31) as usize;
        let immediate = word as u16;
        let signed = Operand::Constant(i64::from(immediate as i16) as u64);
        let unsigned = Operand::Constant(u64::from(immediate));
        let (output, operation, right) = match word >> 26 {
            0 if word & 0x7c0 == 0 => {
                let operation = match word & 63 {
                    0x21 if has_cop0 => Binary::WordAdd,
                    0x23 if has_cop0 => Binary::WordSubtract,
                    0x24 => Binary::And,
                    0x25 => Binary::Or,
                    0x26 => Binary::Xor,
                    0x27 => Binary::Nor,
                    0x2a => Binary::SignedLessThan,
                    0x2b => Binary::UnsignedLessThan,
                    _ => return None,
                };
                (
                    ((word >> 11) & 31) as usize,
                    operation,
                    Operand::register(rt),
                )
            }
            // The portable profiles retain their reference operand restrictions.
            0x09 if has_cop0 => (rt, Binary::WordAdd, signed),
            0x0a => (rt, Binary::SignedLessThan, signed),
            0x0b => (rt, Binary::UnsignedLessThan, signed),
            0x0c => (rt, Binary::And, unsigned),
            0x0d => (rt, Binary::Or, unsigned),
            0x0e => (rt, Binary::Xor, unsigned),
            0x0f if rs == 0 => {
                return Some(Self {
                    output: rt,
                    expression: Expression::Value(Operand::Constant(
                        (i64::from(immediate as i16) << 16) as u64,
                    )),
                });
            }
            _ => return None,
        };
        Some(Self {
            output,
            expression: Expression::simplify(operation, Operand::register(rs), right),
        })
    }

    pub(crate) fn write(self, registers: &mut [u64; 32]) {
        if self.output != 0 {
            registers[self.output] = self.expression.evaluate(registers);
        }
    }
}
