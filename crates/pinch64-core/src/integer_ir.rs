// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{
    Access, SoftwareException, VirtualAddress,
    cop0::{Cop0, Cop0Move},
    cop1::{Cop1Binary, Cop1Condition, Cop1MemoryOp, Cop1Transfer, Cop1Unary},
    tlb::TlbOperation,
};

/// A lowered VR4300 instruction. The machine applies any bus operation.
pub(crate) struct IntegerOp(pub(crate) Action);

pub(crate) enum Action {
    Write {
        output: usize,
        expression: Expression,
    },
    CheckedArithmetic {
        output: usize,
        operation: CheckedArithmetic,
        left: Operand,
        right: Operand,
    },
    SoftwareException(SoftwareException),
    Sync,
    Cop0Nop,
    ConditionalTrap {
        condition: usize,
        left: Operand,
        right: Operand,
    },
    DirectJump {
        index: u32,
        link: bool,
    },
    RegisterJump {
        source: Operand,
        link: Option<usize>,
    },
    Branch {
        condition: Expression,
        take_when_true: bool,
        likely: bool,
        link: bool,
        displacement: i16,
    },
    Load {
        output: usize,
        base: Operand,
        displacement: i16,
        width: DataWidth,
        unsigned: bool,
    },
    Store {
        source: Operand,
        base: Operand,
        displacement: i16,
        width: DataWidth,
    },
    Linked {
        register: usize,
        base: Operand,
        displacement: i16,
        transfer: LinkedTransfer,
    },
    MoveCop0 {
        gpr: usize,
        transfer: Cop0Move,
    },
    ExceptionReturn,
    Tlb(TlbOperation),
    Cop1Binary(Cop1Binary),
    Cop1Unary(Cop1Unary),
    Cop1Condition(Cop1Condition),
    HiLo {
        operation: HiLoOperation,
        destination: usize,
        left: Operand,
        right: Operand,
    },
    Merge {
        register: usize,
        base: Operand,
        displacement: i16,
        transfer: MergeTransfer,
    },
    Cop1Transfer(Cop1Transfer),
    Cop2Transfer {
        register: usize,
        transfer: Cop2Transfer,
    },
    Cop1Memory {
        operation: Cop1MemoryOp,
        register: usize,
        base: Operand,
        displacement: i16,
    },
    Cache {
        base: Operand,
        displacement: i16,
        operation: usize,
    },
}

pub(crate) enum IntegerEffect {
    Sequential,
    SoftwareException(SoftwareException),
    ConditionalTrap {
        condition: usize,
        left: u64,
        right: u64,
    },
    CheckedArithmetic {
        output: usize,
        value: Option<u64>,
    },
    Jump {
        target: VirtualAddress,
        link: Option<usize>,
    },
    Branch {
        taken: bool,
        likely: bool,
        link: bool,
        displacement: i16,
    },
    Load {
        output: usize,
        address: VirtualAddress,
        width: DataWidth,
        unsigned: bool,
    },
    Store {
        value: u64,
        address: VirtualAddress,
        width: DataWidth,
    },
    Linked {
        register: usize,
        address: VirtualAddress,
        transfer: LinkedTransfer,
    },
    MoveCop0 {
        gpr: usize,
        transfer: Cop0Move,
    },
    ExceptionReturn,
    Tlb(TlbOperation),
    Cop1Binary(Cop1Binary),
    Cop1Unary(Cop1Unary),
    Cop1Condition(Cop1Condition),
    HiLo {
        operation: HiLoOperation,
        destination: usize,
        left: u64,
        right: u64,
    },
    Merge {
        register: usize,
        address: VirtualAddress,
        transfer: MergeTransfer,
    },
    Cop1Transfer(Cop1Transfer),
    Cop2Transfer {
        register: usize,
        transfer: Cop2Transfer,
    },
    Cop1Memory {
        operation: Cop1MemoryOp,
        register: usize,
        address: VirtualAddress,
    },
    Cache {
        address: VirtualAddress,
        operation: usize,
    },
}

pub(crate) enum CheckedArithmetic {
    WordAdd,
    WordSubtract,
    DoublewordAdd,
    DoublewordSubtract,
}

impl CheckedArithmetic {
    pub(crate) fn decode_special(function: u32) -> Option<Self> {
        match function {
            0x20 => Some(Self::WordAdd),
            0x22 => Some(Self::WordSubtract),
            0x2c => Some(Self::DoublewordAdd),
            0x2e => Some(Self::DoublewordSubtract),
            _ => None,
        }
    }

    pub(crate) fn evaluate(self, left: u64, right: u64) -> Option<u64> {
        match self {
            Self::WordAdd => (left as i32)
                .checked_add(right as i32)
                .map(|value| value as i64 as u64),
            Self::WordSubtract => (left as i32)
                .checked_sub(right as i32)
                .map(|value| value as i64 as u64),
            Self::DoublewordAdd => (left as i64)
                .checked_add(right as i64)
                .map(|value| value as u64),
            Self::DoublewordSubtract => (left as i64)
                .checked_sub(right as i64)
                .map(|value| value as u64),
        }
    }
}

pub(crate) enum HiLoOperation {
    ReadHi,
    ReadLo,
    WriteHi,
    WriteLo,
    MultiplyWord { signed: bool },
    MultiplyDoubleword { signed: bool },
    Divide { word: bool, signed: bool },
}

impl HiLoOperation {
    pub(crate) fn decode(instruction: u32) -> Option<Self> {
        let function = instruction & 63;
        // Pinned CPURegisterDependency exercises extra register fields on
        // HI/LO moves. This decoder refuses their shift field: see `plain_special`.
        match function {
            0x10 if instruction & 0x0000_07c0 == 0 => Some(Self::ReadHi),
            0x12 if instruction & 0x0000_07c0 == 0 => Some(Self::ReadLo),
            0x11 if instruction & 0x0000_07c0 == 0 => Some(Self::WriteHi),
            0x13 if instruction & 0x0000_07c0 == 0 => Some(Self::WriteLo),
            0x18 | 0x19 if instruction & 0x0000_ffc0 == 0 => Some(Self::MultiplyWord {
                signed: function == 0x18,
            }),
            0x1c | 0x1d if instruction & 0x0000_ffc0 == 0 => Some(Self::MultiplyDoubleword {
                signed: function == 0x1c,
            }),
            0x1a | 0x1b | 0x1e | 0x1f if instruction & 0x0000_ffc0 == 0 => Some(Self::Divide {
                word: matches!(function, 0x1a | 0x1b),
                signed: function & 1 == 0,
            }),
            _ => None,
        }
    }
}

pub(crate) enum DataWidth {
    Byte,
    Halfword,
    Word,
    Doubleword,
}

impl DataWidth {
    pub(crate) fn store(opcode: u32) -> Option<Self> {
        match opcode {
            0x28 => Some(Self::Byte),
            0x29 => Some(Self::Halfword),
            0x2b => Some(Self::Word),
            0x3f => Some(Self::Doubleword),
            _ => None,
        }
    }
}

pub(crate) enum Cop2Transfer {
    ReadWord,
    ReadDoubleword,
    WriteWord,
    WriteDoubleword,
}

impl Cop2Transfer {
    pub(crate) const FIXED_FIELDS: u32 = 0xffe0_07ff;

    pub(crate) fn decode(word: u32) -> Option<Self> {
        match word & Self::FIXED_FIELDS {
            0x4800_0000 | 0x4840_0000 => Some(Self::ReadWord),
            0x4820_0000 => Some(Self::ReadDoubleword),
            0x4880_0000 | 0x48c0_0000 => Some(Self::WriteWord),
            0x48a0_0000 => Some(Self::WriteDoubleword),
            _ => None,
        }
    }

    pub(crate) fn doubleword(&self) -> bool {
        matches!(self, Self::ReadDoubleword | Self::WriteDoubleword)
    }
}

pub(crate) enum LinkedTransfer {
    LoadWord,
    LoadDoubleword,
    StoreWord,
    StoreDoubleword,
}

impl LinkedTransfer {
    pub(crate) fn decode(opcode: u32) -> Option<Self> {
        match opcode {
            0x30 => Some(Self::LoadWord),
            0x34 => Some(Self::LoadDoubleword),
            0x38 => Some(Self::StoreWord),
            0x3c => Some(Self::StoreDoubleword),
            _ => None,
        }
    }

    fn doubleword(&self) -> bool {
        matches!(self, Self::LoadDoubleword | Self::StoreDoubleword)
    }

    pub(crate) fn width(&self) -> usize {
        if self.doubleword() { 8 } else { 4 }
    }
}

pub(crate) struct MergeTransfer {
    pub(crate) access: Access,
    pub(crate) width: usize,
    pub(crate) left: bool,
}

impl MergeTransfer {
    pub(crate) fn decode(opcode: u32) -> Option<Self> {
        let (access, width, left) = match opcode {
            0x1a => (Access::Load, 8, true),
            0x1b => (Access::Load, 8, false),
            0x22 => (Access::Load, 4, true),
            0x26 => (Access::Load, 4, false),
            0x2a => (Access::Store, 4, true),
            0x2c => (Access::Store, 8, true),
            0x2d => (Access::Store, 8, false),
            0x2e => (Access::Store, 4, false),
            _ => return None,
        };
        Some(Self {
            access,
            width,
            left,
        })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Operand {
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

    pub(crate) fn evaluate(self, registers: &[u64; 32]) -> u64 {
        match self {
            Self::Constant(value) => value,
            Self::Register(index) => registers[index],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Binary {
    Equal,
    SignedLessThan,
    UnsignedLessThan,
    And,
    Or,
    Xor,
    Nor,
    WordAdd,
    WordSubtract,
    DoublewordAdd,
    DoublewordSubtract,
    WordShiftLeft,
    WordShiftRightLogical,
    WordShiftRightArithmetic,
    DoublewordShiftLeft,
    DoublewordShiftRightLogical,
    DoublewordShiftRightArithmetic,
}

impl Binary {
    fn evaluate(self, left: u64, right: u64) -> u64 {
        match self {
            Self::Equal => u64::from(left == right),
            Self::SignedLessThan => u64::from((left as i64) < (right as i64)),
            Self::UnsignedLessThan => u64::from(left < right),
            Self::And => left & right,
            Self::Or => left | right,
            Self::Xor => left ^ right,
            Self::Nor => !(left | right),
            Self::WordAdd => (left as i32).wrapping_add(right as i32) as i64 as u64,
            Self::WordSubtract => (left as i32).wrapping_sub(right as i32) as i64 as u64,
            Self::DoublewordAdd => left.wrapping_add(right),
            Self::DoublewordSubtract => left.wrapping_sub(right),
            Self::WordShiftLeft => ((left as u32) << (right & 31)) as i32 as i64 as u64,
            Self::WordShiftRightLogical => ((left as u32) >> (right & 31)) as i32 as i64 as u64,
            // VR4300 SRA takes bits above bit 31 before sign-extending the result.
            Self::WordShiftRightArithmetic => ((left as i64) >> (right & 31)) as i32 as i64 as u64,
            Self::DoublewordShiftLeft => left << (right & 63),
            Self::DoublewordShiftRightLogical => left >> (right & 63),
            Self::DoublewordShiftRightArithmetic => ((left as i64) >> (right & 63)) as u64,
        }
    }
}

/// A VR4300 SPECIAL word without the fixed fields that the decoders below
/// refuse. NEC U10504EJ7V0UM00 6.4.13 reserves a SPECIAL instruction by its
/// sub-opcode alone, so these fields raise no exception. That they change
/// nothing else is inferred from the pinned ares interpreter. Extra fields
/// that the decoders take themselves stay in the word.
pub(crate) fn plain_special(word: u32) -> u32 {
    const RT: u32 = 0x001f_0000;
    const RD: u32 = 0x0000_f800;
    const SHIFT: u32 = 0x0000_07c0;
    let fixed = match word & 63 {
        0x04 | 0x06 | 0x07 | 0x10..=0x14 | 0x16 | 0x17 | 0x20..=0x27 | 0x2a..=0x2f => SHIFT,
        0x08 => RT | RD | SHIFT,
        0x09 => RT | SHIFT,
        0x0f => !63,
        0x18..=0x1f => RD | SHIFT,
        _ => 0,
    };
    word & !fixed
}

// The pinned CPU dependency cases use SYNC with sa=1 and extra
// register fields. This decoder leaves other subtypes to the interpreter.
pub(crate) fn sync_encoding(word: u32) -> bool {
    word == 0x0000_000f || word & 0xfc00_07ff == 0x004f
}

pub(crate) struct DoublewordShift {
    operation: Binary,
    count: Operand,
}

impl DoublewordShift {
    pub(crate) fn decode(word: u32, allow_extra_rs: bool) -> Option<Self> {
        let rs = ((word >> 21) & 31) as usize;
        let shift = u64::from((word >> 6) & 31);
        let function = word & 63;
        let count = match function {
            0x14 | 0x16 | 0x17 if shift == 0 => Operand::register(rs),
            0x38 | 0x3a | 0x3b if rs == 0 || allow_extra_rs => Operand::Constant(shift),
            0x3c | 0x3e | 0x3f if rs == 0 || allow_extra_rs => Operand::Constant(shift + 32),
            _ => return None,
        };
        let operation = match function & 3 {
            0 => Binary::DoublewordShiftLeft,
            2 => Binary::DoublewordShiftRightLogical,
            _ => Binary::DoublewordShiftRightArithmetic,
        };
        Some(Self { operation, count })
    }

    pub(crate) fn evaluate(self, value: u64, registers: &[u64; 32]) -> u64 {
        self.operation
            .evaluate(value, self.count.evaluate(registers))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Expression {
    Value(Operand),
    Binary(Binary, Operand, Operand),
}

impl Expression {
    fn simplify(operation: Binary, left: Operand, right: Operand) -> Self {
        use Binary::{And, Equal, Or, SignedLessThan, UnsignedLessThan, Xor};
        use Operand::Constant;
        match (operation, left, right) {
            (_, Constant(left), Constant(right)) => {
                Self::Value(Constant(operation.evaluate(left, right)))
            }
            (And, Constant(0), _) | (And, _, Constant(0)) => Self::Value(Constant(0)),
            (Or | Xor, Constant(0), input) | (Or | Xor, input, Constant(0)) => Self::Value(input),
            (And | Or, left, right) if left == right => Self::Value(left),
            (Equal, left, right) if left == right => Self::Value(Constant(1)),
            (Xor | SignedLessThan | UnsignedLessThan, left, right) if left == right => {
                Self::Value(Constant(0))
            }
            _ => Self::Binary(operation, left, right),
        }
    }

    pub(crate) fn evaluate(self, registers: &[u64; 32]) -> u64 {
        match self {
            Self::Value(operand) => operand.evaluate(registers),
            Self::Binary(operation, left, right) => {
                operation.evaluate(left.evaluate(registers), right.evaluate(registers))
            }
        }
    }
}

pub(crate) fn direct_jump_target(pc: VirtualAddress, index: u32) -> VirtualAddress {
    // J and JAL select the high bits from the address of the delay slot.
    VirtualAddress((pc.0.wrapping_add(4) & !0x0fff_ffff) | (u64::from(index) << 2))
}

pub(crate) fn supported_cache_op(operation: usize) -> bool {
    matches!(
        operation,
        0 | 1 | 4 | 5 | 8 | 9 | 0x0d | 0x10 | 0x11 | 0x14 | 0x15 | 0x18 | 0x19
    )
}

impl IntegerOp {
    pub(crate) fn lower(word: u32, cop0: Option<&Cop0>) -> Option<Self> {
        let has_cop0 = cop0.is_some();
        let opcode = word >> 26;
        let rs = ((word >> 21) & 31) as usize;
        let rt = ((word >> 16) & 31) as usize;
        let shift = (word >> 6) & 31;
        let function = word & 63;
        let immediate = word as u16;
        let signed = Operand::Constant(i64::from(immediate as i16) as u64);
        let unsigned = Operand::Constant(u64::from(immediate));
        let (output, operation, right) = match opcode {
            0 if has_cop0 && matches!(function, 0 | 2 | 3 | 4 | 6 | 7) => {
                let immediate_count = Operand::Constant(u64::from(shift));
                let register_count = Operand::register(rs);
                let (operation, count) = match (function, shift) {
                    (0, _) => (Binary::WordShiftLeft, immediate_count),
                    (2, _) => (Binary::WordShiftRightLogical, immediate_count),
                    (3, _) => (Binary::WordShiftRightArithmetic, immediate_count),
                    (4, 0) => (Binary::WordShiftLeft, register_count),
                    (6, 0) => (Binary::WordShiftRightLogical, register_count),
                    (7, 0) => (Binary::WordShiftRightArithmetic, register_count),
                    _ => return None,
                };
                return Some(Self(Action::Write {
                    output: ((word >> 11) & 31) as usize,
                    expression: Expression::simplify(operation, Operand::register(rt), count),
                }));
            }
            0 if function == 0x08 && word & 0x001f_ffc0 == 0 => {
                return Some(Self(Action::RegisterJump {
                    source: Operand::register(rs),
                    link: None,
                }));
            }
            0 if function == 0x09 && word & 0x001f_07c0 == 0 => {
                let destination = ((word >> 11) & 31) as usize;
                if rs == destination && !has_cop0 {
                    return None;
                }
                return Some(Self(Action::RegisterJump {
                    source: Operand::register(rs),
                    link: Some(destination),
                }));
            }
            0 if has_cop0
                && matches!(function, 0x10..=0x13 | 0x18..=0x1f)
                && (function < 0x1c || !cop0.is_some_and(Cop0::restrict_doubleword_operations)) =>
            {
                return Some(Self(Action::HiLo {
                    operation: HiLoOperation::decode(word)?,
                    destination: ((word >> 11) & 31) as usize,
                    left: Operand::register(rs),
                    right: Operand::register(rt),
                }));
            }
            0 if matches!(
                function,
                0x14 | 0x16 | 0x17 | 0x38 | 0x3a | 0x3b | 0x3c | 0x3e | 0x3f
            ) && cop0.is_some_and(|cop0| !cop0.restrict_doubleword_operations()) =>
            {
                let shift = DoublewordShift::decode(word, true)?;
                return Some(Self(Action::Write {
                    output: ((word >> 11) & 31) as usize,
                    expression: Expression::simplify(
                        shift.operation,
                        Operand::register(rt),
                        shift.count,
                    ),
                }));
            }
            0 if has_cop0 && function == 0x0c => {
                return Some(Self(Action::SoftwareException(SoftwareException::Syscall)));
            }
            0 if has_cop0 && function == 0x0d => {
                return Some(Self(Action::SoftwareException(
                    SoftwareException::Breakpoint,
                )));
            }
            0 if has_cop0 && sync_encoding(word) => return Some(Self(Action::Sync)),
            0 if has_cop0 && matches!(function, 0x30..=0x34 | 0x36) => {
                return Some(Self(Action::ConditionalTrap {
                    condition: (function & 7) as usize,
                    left: Operand::register(rs),
                    right: Operand::register(rt),
                }));
            }
            0 if shift == 0 => {
                let operation = match function {
                    0x20 | 0x22 | 0x2c | 0x2e
                        if has_cop0
                            && (function < 0x2c
                                || !cop0.is_some_and(Cop0::restrict_doubleword_operations)) =>
                    {
                        return Some(Self(Action::CheckedArithmetic {
                            output: ((word >> 11) & 31) as usize,
                            operation: CheckedArithmetic::decode_special(function)?,
                            left: Operand::register(rs),
                            right: Operand::register(rt),
                        }));
                    }
                    0x21 if has_cop0 => Binary::WordAdd,
                    0x23 if has_cop0 => Binary::WordSubtract,
                    0x24 => Binary::And,
                    0x25 => Binary::Or,
                    0x26 => Binary::Xor,
                    0x27 => Binary::Nor,
                    0x2a => Binary::SignedLessThan,
                    0x2b => Binary::UnsignedLessThan,
                    0x2d | 0x2f
                        if has_cop0 && !cop0.is_some_and(Cop0::restrict_doubleword_operations) =>
                    {
                        if function == 0x2d {
                            Binary::DoublewordAdd
                        } else {
                            Binary::DoublewordSubtract
                        }
                    }
                    _ => return None,
                };
                (
                    ((word >> 11) & 31) as usize,
                    operation,
                    Operand::register(rt),
                )
            }
            0x01 if has_cop0 && matches!(rt, 8..=12 | 14) => {
                return Some(Self(Action::ConditionalTrap {
                    condition: rt & 7,
                    left: Operand::register(rs),
                    right: signed,
                }));
            }
            0x01 if matches!(rt, 0..=3 | 0x10..=0x13) => {
                let link = rt & 0x10 != 0;
                if link && rs == 31 && (rt != 0x11 || !has_cop0) {
                    return None;
                }
                return Some(Self(Action::Branch {
                    condition: Expression::simplify(
                        Binary::SignedLessThan,
                        Operand::register(rs),
                        Operand::Constant(0),
                    ),
                    take_when_true: rt & 1 == 0,
                    likely: rt & 2 != 0,
                    link,
                    displacement: immediate as i16,
                }));
            }
            0x02 | 0x03 => {
                return Some(Self(Action::DirectJump {
                    index: word & 0x03ff_ffff,
                    link: opcode == 0x03,
                }));
            }
            0x04 | 0x05 | 0x14 | 0x15 => {
                return Some(Self(Action::Branch {
                    condition: Expression::simplify(
                        Binary::Equal,
                        Operand::register(rs),
                        Operand::register(rt),
                    ),
                    take_when_true: opcode & 1 == 0,
                    likely: opcode & 0x10 != 0,
                    link: false,
                    displacement: immediate as i16,
                }));
            }
            0x06 | 0x07 | 0x16 | 0x17 if rt == 0 || has_cop0 => {
                return Some(Self(Action::Branch {
                    condition: Expression::simplify(
                        Binary::SignedLessThan,
                        Operand::Constant(0),
                        Operand::register(rs),
                    ),
                    take_when_true: opcode & 1 != 0,
                    likely: opcode & 0x10 != 0,
                    link: false,
                    displacement: immediate as i16,
                }));
            }
            0x08 if has_cop0 => {
                return Some(Self(Action::CheckedArithmetic {
                    output: rt,
                    operation: CheckedArithmetic::WordAdd,
                    left: Operand::register(rs),
                    right: signed,
                }));
            }
            // The portable profiles retain their reference operand restrictions.
            0x09 if has_cop0 => (rt, Binary::WordAdd, signed),
            0x0a => (rt, Binary::SignedLessThan, signed),
            0x0b => (rt, Binary::UnsignedLessThan, signed),
            0x0c => (rt, Binary::And, unsigned),
            0x0d => (rt, Binary::Or, unsigned),
            0x0e => (rt, Binary::Xor, unsigned),
            0x0f if rs == 0 || has_cop0 => {
                return Some(Self(Action::Write {
                    output: rt,
                    expression: Expression::Value(Operand::Constant(
                        (i64::from(immediate as i16) << 16) as u64,
                    )),
                }));
            }
            0x10 if cop0.is_some_and(Cop0::cop0_usable) => {
                let operation = word & Cop0::CO_FUNCTION_MASK;
                if operation == Cop0::ERET {
                    return Some(Self(Action::ExceptionReturn));
                }
                if let Some(operation) = TlbOperation::decode(operation) {
                    return Some(Self(Action::Tlb(operation)));
                }
                if Cop0::control_nop(word) || (word & 0x0200_0000 != 0 && operation != Cop0::RFE) {
                    return Some(Self(Action::Cop0Nop));
                }
                return Some(Self(Action::MoveCop0 {
                    gpr: rt,
                    transfer: Cop0Move::decode(word)?,
                }));
            }
            0x18 if has_cop0 && !cop0.is_some_and(Cop0::restrict_doubleword_operations) => {
                return Some(Self(Action::CheckedArithmetic {
                    output: rt,
                    operation: CheckedArithmetic::DoublewordAdd,
                    left: Operand::register(rs),
                    right: signed,
                }));
            }
            0x19 if has_cop0 && !cop0.is_some_and(Cop0::restrict_doubleword_operations) => {
                (rt, Binary::DoublewordAdd, signed)
            }
            0x11 if cop0.is_some_and(Cop0::cop1_usable) => {
                if let Some(transfer) = Cop1Transfer::decode(word) {
                    return Some(Self(Action::Cop1Transfer(transfer)));
                }
                if let Some(condition) = Cop1Condition::decode(word) {
                    return Some(Self(Action::Cop1Condition(condition)));
                }
                if let Some(operation) = Cop1Binary::decode(word) {
                    return Some(Self(Action::Cop1Binary(operation)));
                }
                return Some(Self(Action::Cop1Unary(Cop1Unary::decode(word)?)));
            }
            0x12 if cop0.is_some_and(Cop0::cop2_usable) => {
                return Some(Self(Action::Cop2Transfer {
                    register: rt,
                    transfer: Cop2Transfer::decode(word)?,
                }));
            }
            0x20 | 0x21 | 0x23..=0x25 | 0x27 | 0x37
                if !matches!(opcode, 0x27 | 0x37)
                    || !cop0.is_some_and(Cop0::restrict_doubleword_operations) =>
            {
                return Some(Self(Action::Load {
                    output: rt,
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                    width: match opcode {
                        0x20 | 0x24 => DataWidth::Byte,
                        0x21 | 0x25 => DataWidth::Halfword,
                        0x37 => DataWidth::Doubleword,
                        _ => DataWidth::Word,
                    },
                    unsigned: matches!(opcode, 0x24 | 0x25 | 0x27),
                }));
            }
            0x30 | 0x34 | 0x38 | 0x3c if has_cop0 => {
                let transfer = LinkedTransfer::decode(opcode)?;
                if transfer.doubleword() && cop0.is_some_and(Cop0::restrict_doubleword_operations) {
                    return None;
                }
                return Some(Self(Action::Linked {
                    register: rt,
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                    transfer,
                }));
            }
            0x31 | 0x35 | 0x39 | 0x3d if cop0.is_some_and(Cop0::cop1_usable) => {
                return Some(Self(Action::Cop1Memory {
                    operation: Cop1MemoryOp::decode(opcode)?,
                    register: rt,
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                }));
            }
            0x2f if cop0.is_some_and(Cop0::cop0_usable) && supported_cache_op(rt) => {
                return Some(Self(Action::Cache {
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                    operation: rt,
                }));
            }
            0x28 | 0x29 | 0x2b | 0x3f
                if opcode != 0x3f || !cop0.is_some_and(Cop0::restrict_doubleword_operations) =>
            {
                return Some(Self(Action::Store {
                    source: Operand::register(rt),
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                    width: DataWidth::store(opcode).expect("decoded store"),
                }));
            }
            _ => {
                let transfer = MergeTransfer::decode(opcode)?;
                if !has_cop0
                    || (transfer.width == 8
                        && cop0.is_some_and(Cop0::restrict_doubleword_operations))
                {
                    return None;
                }
                return Some(Self(Action::Merge {
                    register: rt,
                    base: Operand::register(rs),
                    displacement: immediate as i16,
                    transfer,
                }));
            }
        };
        Some(Self(Action::Write {
            output,
            expression: Expression::simplify(operation, Operand::register(rs), right),
        }))
    }

    pub(crate) fn execute(self, registers: &mut [u64; 32], pc: VirtualAddress) -> IntegerEffect {
        match self.0 {
            Action::Write { output, expression } => {
                if output != 0 {
                    registers[output] = expression.evaluate(registers);
                }
                IntegerEffect::Sequential
            }
            Action::CheckedArithmetic {
                output,
                operation,
                left,
                right,
            } => IntegerEffect::CheckedArithmetic {
                output,
                value: operation.evaluate(left.evaluate(registers), right.evaluate(registers)),
            },
            Action::SoftwareException(exception) => IntegerEffect::SoftwareException(exception),
            Action::Sync | Action::Cop0Nop => IntegerEffect::Sequential,
            Action::ConditionalTrap {
                condition,
                left,
                right,
            } => IntegerEffect::ConditionalTrap {
                condition,
                left: left.evaluate(registers),
                right: right.evaluate(registers),
            },
            Action::DirectJump { index, link } => IntegerEffect::Jump {
                target: direct_jump_target(pc, index),
                link: link.then_some(31),
            },
            Action::RegisterJump { source, link } => IntegerEffect::Jump {
                target: VirtualAddress(source.evaluate(registers)),
                link,
            },
            Action::Branch {
                condition,
                take_when_true,
                likely,
                link,
                displacement,
            } => IntegerEffect::Branch {
                taken: (condition.evaluate(registers) != 0) == take_when_true,
                likely,
                link,
                displacement,
            },
            Action::Load {
                output,
                base,
                displacement,
                width,
                unsigned,
            } => IntegerEffect::Load {
                output,
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
                width,
                unsigned,
            },
            Action::Store {
                source,
                base,
                displacement,
                width,
            } => IntegerEffect::Store {
                value: source.evaluate(registers),
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
                width,
            },
            Action::Linked {
                register,
                base,
                displacement,
                transfer,
            } => IntegerEffect::Linked {
                register,
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
                transfer,
            },
            Action::MoveCop0 { gpr, transfer } => IntegerEffect::MoveCop0 { gpr, transfer },
            Action::ExceptionReturn => IntegerEffect::ExceptionReturn,
            Action::Tlb(operation) => IntegerEffect::Tlb(operation),
            Action::Cop1Binary(operation) => IntegerEffect::Cop1Binary(operation),
            Action::Cop1Unary(operation) => IntegerEffect::Cop1Unary(operation),
            Action::Cop1Condition(operation) => IntegerEffect::Cop1Condition(operation),
            Action::HiLo {
                operation,
                destination,
                left,
                right,
            } => IntegerEffect::HiLo {
                operation,
                destination,
                left: left.evaluate(registers),
                right: right.evaluate(registers),
            },
            Action::Merge {
                register,
                base,
                displacement,
                transfer,
            } => IntegerEffect::Merge {
                register,
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
                transfer,
            },
            Action::Cop1Transfer(transfer) => IntegerEffect::Cop1Transfer(transfer),
            Action::Cop2Transfer { register, transfer } => {
                IntegerEffect::Cop2Transfer { register, transfer }
            }
            Action::Cop1Memory {
                operation,
                register,
                base,
                displacement,
            } => IntegerEffect::Cop1Memory {
                operation,
                register,
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
            },
            Action::Cache {
                base,
                displacement,
                operation,
            } => IntegerEffect::Cache {
                address: VirtualAddress(
                    base.evaluate(registers)
                        .wrapping_add_signed(i64::from(displacement)),
                ),
                operation,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cop0, IntegerEffect, IntegerOp, SoftwareException, VirtualAddress};

    #[test]
    fn syscall_and_break_lower_only_in_cop0_profiles() {
        let cop0 = Cop0::default();
        for (function, expected) in [
            (0x0c, SoftwareException::Syscall),
            (0x0d, SoftwareException::Breakpoint),
        ] {
            for code in [0, 0x12345, 0xfffff] {
                let word = (code << 6) | function;
                let operation = IntegerOp::lower(word, Some(&cop0)).expect("covered exception");
                let mut registers = [0x1234; 32];
                registers[0] = 0;
                let before = registers;
                let effect = operation.execute(&mut registers, VirtualAddress(0));
                assert!(
                    matches!(effect, IntegerEffect::SoftwareException(actual) if actual == expected)
                );
                assert_eq!(registers, before);
                assert!(IntegerOp::lower(word, None).is_none(), "{word:08x}");
            }
        }
    }
}
