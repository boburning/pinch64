// SPDX-License-Identifier: GPL-3.0-or-later

//! Integer prefixes with an optional final conditional branch and slot.

use super::{
    AbiParam, Allocation, Expression, FunctionBuilder, FunctionBuilderContext, InstBuilder, IntCC,
    MemFlagsData, Module, Operand, REGISTER_COUNT, Value, emit_expression, emit_operand,
    finish_code, host_module, register_variables, types, validate_expression, validate_operand,
};
use cranelift_codegen::ir::{StackSlotData, StackSlotKind};

#[derive(Clone, Copy)]
pub enum Step {
    /// Sample before executing the single remaining step. The core owns
    /// the polarity and the two successor PCs.
    Branch { condition: Expression },
    Write {
        output: usize,
        expression: Expression,
    },
    Load {
        output: usize,
        address: Expression,
        tag: u32,
    },
    Store {
        source: Operand,
        address: Expression,
        tag: u32,
    },
}

type Transfer<F> = extern "C" fn(&mut F, u32, u64, &mut u64) -> u32;
type Entry<F> = unsafe extern "C" fn(*mut u64, &mut F, Transfer<F>, u32) -> u32;

#[derive(Debug, PartialEq, Eq)]
pub struct BlockProgress {
    pub retired: usize,
    /// The predicate sampled by a retired branch, even if its slot
    /// refused a transfer. False when the branch did not execute.
    pub condition: bool,
}

// The low bits count at most 32 retirements. Keep the sampled predicate
// in the same scalar return value through a possible slot side exit.
const CONDITION: u32 = 1 << 16;

fn progress(builder: &mut FunctionBuilder, retired: usize, flag: Option<Value>) -> Value {
    let count = builder.ins().iconst(types::I32, retired as i64);
    match flag {
        Some(bit) => builder.ins().bor(count, bit),
        None => count,
    }
}

extern "C" fn transfer<F>(memory: &mut F, tag: u32, address: u64, operand: &mut u64) -> u32
where
    F: FnMut(u32, u64, u64) -> Option<u64>,
{
    match memory(tag, address, *operand) {
        Some(value) => {
            *operand = value;
            1
        }
        None => 0,
    }
}

pub struct CompiledBlock {
    _allocation: Allocation,
    entry: *const u8,
    code_bytes: usize,
}

impl CompiledBlock {
    pub fn compile(steps: &[Step]) -> Result<Self, String> {
        if steps.is_empty() || steps.len() > 32 {
            return Err("invalid block length".to_owned());
        }
        for (index, &step) in steps.iter().enumerate() {
            match step {
                Step::Branch { condition } => {
                    if index + 2 != steps.len() {
                        return Err("a terminal branch needs exactly one slot".to_owned());
                    }
                    validate_expression(condition)?;
                }
                Step::Write { output, expression }
                | Step::Load {
                    output,
                    address: expression,
                    ..
                } => {
                    validate_operand(Operand::Register(output))?;
                    validate_expression(expression)?;
                }
                Step::Store {
                    source, address, ..
                } => {
                    validate_operand(source)?;
                    validate_expression(address)?;
                }
            }
        }
        let mut allocation = host_module()?;
        let module = allocation.0.as_mut().expect("live module");
        let target = module.target_config();
        let ptr = target.pointer_type();
        let mut context = module.make_context();
        let mut signature = module.make_signature();
        signature
            .params
            .extend([ptr, ptr, ptr, types::I32].map(AbiParam::new));
        signature.returns.push(AbiParam::new(types::I32));
        let id = module
            .declare_anonymous_function(&signature)
            .map_err(|e| e.to_string())?;
        context.func.signature = signature;
        let mut access = module.make_signature();
        access
            .params
            .extend([ptr, types::I32, types::I64, ptr].map(AbiParam::new));
        access.returns.push(AbiParam::new(types::I32));

        let mut frontend = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend);
        let signature = builder.import_signature(access);
        // A single initialized, 8-byte aligned scalar for synchronous transfers.
        let slot =
            builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let entry = builder.create_block();
        let exit = builder.create_block();
        let retired = builder.append_block_param(exit, types::I32);
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        let [registers, memory, handler, include_branch] =
            builder.block_params(entry).try_into().expect("signature");
        let variables = register_variables(&mut builder, registers, false);
        let mut flag = None;

        for (index, &step) in steps.iter().enumerate() {
            let (output, value) = match step {
                Step::Branch { condition } => {
                    let prefix = progress(&mut builder, index, None);
                    let take = builder.create_block();
                    builder
                        .ins()
                        .brif(include_branch, take, &[], exit, &[prefix.into()]);
                    builder.switch_to_block(take);
                    let value = emit_expression(&mut builder, &variables, condition);
                    let yes = builder.ins().icmp_imm_u(IntCC::NotEqual, value, 0);
                    let bit = builder.ins().iconst(types::I32, i64::from(CONDITION));
                    let zero = builder.ins().iconst(types::I32, 0);
                    flag = Some(builder.ins().select(yes, bit, zero));
                    continue;
                }
                Step::Write { output, expression } => (
                    output,
                    emit_expression(&mut builder, &variables, expression),
                ),
                Step::Load { address, tag, .. } | Step::Store { address, tag, .. } => {
                    let address = emit_expression(&mut builder, &variables, address);
                    let tag = builder.ins().iconst(types::I32, i64::from(tag));
                    let operand = match step {
                        Step::Store { source, .. } => {
                            emit_operand(&mut builder, &variables, source)
                        }
                        _ => builder.ins().iconst(types::I64, 0),
                    };
                    builder.ins().stack_store(ptr, operand, slot, 0);
                    let scratch = builder.ins().stack_addr(ptr, slot, 0);
                    let call = builder.ins().call_indirect(
                        signature,
                        handler,
                        &[memory, tag, address, scratch],
                    );
                    let ok = builder.inst_results(call)[0];
                    let completed = progress(&mut builder, index, flag);
                    let next = builder.create_block();
                    builder.ins().brif(ok, next, &[], exit, &[completed.into()]);
                    builder.switch_to_block(next);
                    let Step::Load { output, .. } = step else {
                        continue;
                    };
                    (output, builder.ins().stack_load(ptr, types::I64, slot, 0))
                }
            };
            if output != 0 {
                builder.def_var(variables[output], value);
                builder.ins().store(
                    MemFlagsData::trusted(),
                    value,
                    registers,
                    (output * 8) as i32,
                );
            }
        }
        let completed = progress(&mut builder, steps.len(), flag);
        builder.ins().jump(exit, &[completed.into()]);
        builder.switch_to_block(exit);
        builder.ins().return_(&[retired]);
        builder.seal_all_blocks();
        builder.finalize(target);
        let (entry, code_bytes) = finish_code(module, id, &mut context)?;
        Ok(Self {
            _allocation: allocation,
            entry,
            code_bytes,
        })
    }

    pub fn code_bytes(&self) -> usize {
        self.code_bytes
    }

    /// Return the completed prefix, excluding a refused transfer. When
    /// `include_branch` is false stop before an optional terminal branch.
    /// The handler must return None before any effect if it cannot perform the
    /// access. It runs through the platform C ABI and must not unwind.
    pub fn run<F>(
        &self,
        registers: &mut [u64; REGISTER_COUNT],
        include_branch: bool,
        mut memory: F,
    ) -> BlockProgress
    where
        F: FnMut(u32, u64, u64) -> Option<u64>,
    {
        // SAFETY: The module uses the platform ABI for both Entry and Transfer.
        // It stays alive for the call. Only validated GPR offsets address the
        // borrowed array. Generated code forwards the untouched, disjoint
        // context to transfer::<F> with an initialized, aligned stack scalar.
        // Neither borrow escapes and no guest value supplies a host pointer.
        let result = unsafe {
            let entry = std::mem::transmute::<*const u8, Entry<F>>(self.entry);
            entry(
                registers.as_mut_ptr(),
                &mut memory,
                transfer::<F>,
                u32::from(include_branch),
            )
        };
        BlockProgress {
            retired: (result & !CONDITION) as usize,
            condition: result & CONDITION != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Binary;
    use Operand::{Immediate, Register};

    #[test]
    fn sample_the_full_predicate_before_the_slot_and_keep_it_across_refusal() {
        let branch = Step::Branch {
            condition: Expression::Value(Register(3)),
        };
        let slot = Step::Load {
            output: 3,
            address: Expression::Value(Register(2)),
            tag: 9,
        };
        for steps in [&[branch][..], &[branch, branch], &[branch, slot, slot]] {
            assert!(CompiledBlock::compile(steps).is_err());
        }
        let code = CompiledBlock::compile(&[branch, slot]).unwrap();
        for predicate in [0, 1 << 62] {
            for (active, reply, retired) in [(false, None, 0), (true, None, 1), (true, Some(1), 2)]
            {
                let mut registers = [0; REGISTER_COUNT];
                registers[2] = 42;
                registers[3] = predicate;
                let mut calls = Vec::new();
                let done = code.run(&mut registers, active, |tag, address, _| {
                    calls.push((tag, address));
                    reply
                });
                let expected = if active { &[(9, 42)][..] } else { &[] };
                assert_eq!(calls, expected);
                assert_eq!(
                    done,
                    BlockProgress {
                        retired,
                        condition: active && predicate != 0
                    }
                );
                assert_eq!(registers[3], reply.unwrap_or(predicate));
            }
        }
    }

    #[test]
    fn transfer_refusal_publishes_only_the_completed_prefix() {
        let code = CompiledBlock::compile(&[
            Step::Load {
                output: 31,
                address: Expression::Binary(
                    Binary::DoublewordAdd,
                    Register(31),
                    Immediate(u64::MAX),
                ),
                tag: 1,
            },
            Step::Write {
                output: 2,
                expression: Expression::Binary(Binary::WordAdd, Register(31), Immediate(1)),
            },
            Step::Store {
                source: Register(2),
                address: Expression::Value(Register(31)),
                tag: 2,
            },
            Step::Load {
                output: 0,
                address: Expression::Value(Register(0)),
                tag: 3,
            },
            Step::Write {
                output: 31,
                expression: Expression::Value(Register(0)),
            },
        ])
        .unwrap();
        for stop in [1, 2, 3, 4] {
            let mut registers = [0; REGISTER_COUNT];
            let mut calls = Vec::new();
            let done = code.run(&mut registers, true, |tag, address, value| {
                calls.push((tag, address, value));
                (tag < stop).then_some(0x7fff_ffff)
            });
            let stored = 0xffff_ffff_8000_0000;
            let expected = [(1, u64::MAX, 0), (2, 0x7fff_ffff, stored), (3, 0, 0)];
            assert_eq!(calls, expected[..(stop as usize).min(3)]);
            assert_eq!(done.retired, [0, 2, 3, 5][stop as usize - 1]);
            assert!(!done.condition);
            assert_eq!(registers[0], 0);
            assert_eq!(registers[2], if stop == 1 { 0 } else { stored });
            assert_eq!(
                registers[31],
                if matches!(stop, 2 | 3) {
                    0x7fff_ffff
                } else {
                    0
                }
            );
        }
    }

    #[test]
    fn validate_all_register_references_before_emitting_a_block() {
        let invalid = REGISTER_COUNT;
        let address = Expression::Value(Immediate(1));
        for step in [
            Step::Write {
                output: invalid,
                expression: address,
            },
            Step::Load {
                output: invalid,
                address,
                tag: 0,
            },
            Step::Load {
                output: 1,
                address: Expression::Value(Register(invalid)),
                tag: 0,
            },
            Step::Store {
                source: Register(invalid),
                address,
                tag: 0,
            },
        ] {
            assert!(CompiledBlock::compile(&[step]).is_err());
        }
    }
}
