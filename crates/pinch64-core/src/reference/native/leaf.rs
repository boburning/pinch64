// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded read-only leaves reached by a direct call inside an observed loop.

use std::{num::NonZeroU32, ops::Range};

use pinch64_native::{CompiledLoop, ExitSlot, LoopProgress, Operation, SideExit};

use super::{DecodedLoop, PrefixExit, ReadWord, RegionData, lower_expression, lower_operand};
use crate::integer_ir::{Action, Binary, DataWidth, Expression, HiLoOperation, IntegerOp, Operand};
use crate::{Access, Machine, VirtualAddress, dcache};

const RETURN_TO_LINK: u32 = 0x03e0_0008; // JR ra

pub(super) enum Refusal {
    Unsupported,
    InstructionView,
    ObservationBoundary,
}

pub(super) fn read_words(
    entry: VirtualAddress,
    caller: Range<u64>,
    stop_at: Option<VirtualAddress>,
    words: &mut [u32],
    fetch: impl Fn(VirtualAddress) -> Option<u32>,
) -> Result<usize, Refusal> {
    let read = |index: usize| {
        let address = entry
            .0
            .checked_add(index as u64 * 4)
            .ok_or(Refusal::Unsupported)?;
        if caller.contains(&address) {
            return Err(Refusal::Unsupported);
        }
        if stop_at == Some(VirtualAddress(address)) {
            return Err(Refusal::ObservationBoundary);
        }
        fetch(VirtualAddress(address)).ok_or(Refusal::InstructionView)
    };

    for index in 0..words.len().saturating_sub(1) {
        let word = read(index)?;
        words[index] = word;
        if word == RETURN_TO_LINK {
            words[index + 1] = read(index + 1)?;
            return Ok(index + 2);
        }
    }
    Err(Refusal::Unsupported)
}

impl Machine {
    pub(super) fn run_read_only_leaf(
        &mut self,
        inputs: &[ReadWord],
        code: &CompiledLoop,
        limit: NonZeroU32,
    ) -> Option<LoopProgress> {
        let cop0 = self.cop0.as_ref()?;
        if cop0.watch_lo & 3 != 0 || self.mi_repeat_active() || self.mi_upper_active() {
            return None;
        }

        // Preflight every input against the live kernel translation and
        // cache. Copying hit words has no guest effect. A shared observation
        // deadline keeps them stable through the generated window.
        let layout = self.rdram_map();
        let cache = self.dcache.as_mut()?;
        let mut data = [0; dcache::LINE_BYTES];
        for (source, bytes) in inputs.iter().zip(data.as_chunks_mut::<4>().0) {
            let address = VirtualAddress(
                self.cpu.gpr[source.base].wrapping_add_signed(i64::from(source.displacement)),
            );
            let physical = Self::cached_kernel_physical(cop0, address, Access::Load)
                .filter(|p| p.0.is_multiple_of(4) && layout.range(*p, 4).is_some())?;
            bytes.copy_from_slice(&cache.hit_mut(address, physical)?.read::<4>(physical));
        }
        let mut hi_lo = [self.hi_lo.hi, self.hi_lo.lo];
        let result = code.run_with_hi_lo(&mut self.cpu.gpr, &mut hi_lo, &mut data, limit);
        [self.hi_lo.hi, self.hi_lo.lo] = hi_lo;
        Some(result)
    }
}

fn leaf_slot(word: u32, cop0: &super::super::Cop0) -> Option<Operation> {
    match IntegerOp::lower(word, Some(cop0))?.0 {
        Action::Write { output, expression } if output != 31 => Some(Operation::Write {
            output,
            expression: lower_expression(expression),
        }),
        _ => None,
    }
}

pub(super) fn decode(
    caller: &[u32],
    start: VirtualAddress,
    leaf: &[u32],
    entry: VirtualAddress,
    cop0: &super::super::Cop0,
) -> Option<DecodedLoop> {
    let [_, call_slot, branch, back_slot] = *caller else {
        return None;
    };
    let [body @ .., RETURN_TO_LINK, return_slot] = leaf else {
        return None;
    };
    let Some(IntegerOp(Action::Branch {
        condition,
        take_when_true,
        displacement: -3,
        likely: false,
        link: false,
    })) = IntegerOp::lower(branch, Some(cop0))
    else {
        return None;
    };
    let noop = Operation::Write {
        output: 0,
        expression: pinch64_native::Expression::Value(pinch64_native::Operand::Immediate(0)),
    };
    let mut operations = vec![
        Operation::Write {
            output: 31,
            expression: pinch64_native::Expression::Value(pinch64_native::Operand::Immediate(
                start.0 + 8,
            )),
        },
        leaf_slot(call_slot, cop0)?,
    ];
    let mut inputs = Vec::new();
    let mut divides = Vec::new();
    let mut side_exits = Vec::new();
    let mut sign_extended = 1u32; // architectural zero
    let mut words = body.iter().copied().enumerate();
    while let Some((index, word)) = words.next() {
        let pc = entry.0 + index as u64 * 4;
        let operation = match IntegerOp::lower(word, Some(cop0)).map(|op| op.0) {
            Some(Action::Write { output, expression }) => {
                sign_extended &= !(1 << output) | 1;
                Operation::Write {
                    output,
                    expression: lower_expression(expression),
                }
            }
            Some(Action::Load {
                output,
                base: Operand::Register(base),
                displacement,
                width: DataWidth::Word,
                unsigned: false,
            }) => {
                if inputs.len() == dcache::LINE_BYTES / 4 {
                    return None;
                }
                let offset = 4 * inputs.len() as u8;
                inputs.push(ReadWord { base, displacement });
                sign_extended |= 1 << output;
                Operation::LoadWord { output, offset }
            }
            Some(Action::Branch {
                condition,
                take_when_true,
                displacement,
                likely: false,
                link: false,
            }) if displacement > 0 => {
                let (_, slot) = words.next()?;
                let operation = leaf_slot(slot, cop0)?;
                if let Operation::Write { output, .. } = operation {
                    sign_extended &= !(1 << output) | 1;
                }
                side_exits.push((
                    SideExit {
                        operation: operations.len(),
                        condition: lower_expression(condition),
                        take_when_true,
                        slot: ExitSlot::Always,
                    },
                    PrefixExit {
                        annuls_slot: false,
                        retired: index as u8 + 4, // call, its slot, prefix, branch and slot
                        reads: inputs.len() as u8,
                        target: VirtualAddress(
                            (pc + 4).checked_add_signed(i64::from(displacement) * 4)?,
                        ),
                    },
                ));
                operation
            }
            Some(Action::ConditionalTrap {
                condition: 4,
                left,
                right,
            }) => {
                // A true TEQ must run through the machine's precise trap path.
                side_exits.push((
                    SideExit {
                        operation: operations.len(),
                        condition: lower_expression(Expression::Binary(Binary::Equal, left, right)),
                        take_when_true: true,
                        slot: ExitSlot::ContinueOnly,
                    },
                    PrefixExit {
                        annuls_slot: false,
                        retired: index as u8 + 2,
                        reads: inputs.len() as u8,
                        target: VirtualAddress(pc),
                    },
                ));
                noop
            }
            Some(Action::HiLo {
                operation:
                    HiLoOperation::Divide {
                        word: true,
                        signed: true,
                    },
                left,
                right,
                ..
            }) => {
                if matches!(right, Operand::Register(index) if sign_extended & (1 << index) == 0) {
                    return None;
                }
                divides.push(index as u8 + 3); // call, its slot and leaf through DIV
                Operation::DivideSignedWord {
                    dividend: lower_operand(left),
                    divisor: lower_operand(right),
                }
            }
            Some(Action::HiLo {
                operation: HiLoOperation::ReadHi,
                destination: output,
                ..
            }) => {
                sign_extended &= !(1 << output) | 1;
                Operation::ReadHi { output }
            }
            _ => return None,
        };
        operations.push(operation);
    }
    operations.extend([
        noop,
        leaf_slot(*return_slot, cop0)?,
        leaf_slot(back_slot, cop0)?,
    ]);
    let mut written = 0u32;
    for op in &operations[1..] {
        match *op {
            Operation::Write { output, .. }
            | Operation::LoadWord { output, .. }
            | Operation::ReadHi { output } => written |= 1 << output,
            _ => {}
        }
    }
    let link = 1 << 31;
    if written & link != 0
        || inputs.is_empty()
        || inputs
            .iter()
            .any(|input| (written | link) & (1 << input.base) != 0)
    {
        return None;
    }
    Some(DecodedLoop {
        annul_head_slot: false,
        operations,
        condition,
        take_when_true,
        data: RegionData::ReadOnly {
            inputs: inputs.into(),
            divides: divides.into(),
        },
        side_exits,
    })
}
