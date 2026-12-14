// SPDX-License-Identifier: GPL-3.0-or-later

//! Execute short integer loops with a final uncached halfword store.
//! Decode only resident instructions after observing a taken backedge.
//! An iteration can read cache hits but must not change either cache.
//! Keep its registers private until the final store is known to succeed.

use super::*;
use crate::integer_ir::{Action, Expression, Operand};

const MAX_BODY_WORDS: usize = 22;

enum Operation {
    Write(usize, Expression),
    Read(usize, Operand, Load),
}

#[derive(Clone, Copy)]
enum Load {
    Byte,
    Halfword,
    SignedWord,
}

// KSEG0, kernel mode and cached access were checked at instruction
// fetch. These direct loads cannot fault, fill a line or touch the bus.
fn evaluate(body: &[Operation], machine: &Machine, layout: ri::RdramMap) -> Option<[u64; 32]> {
    let cache = machine.dcache.as_ref()?;
    let mut gpr = machine.cpu.gpr;
    for op in body {
        match *op {
            Operation::Write(out, expression) => gpr[out] = expression.evaluate(&gpr),
            Operation::Read(out, base, load) => {
                let address = VirtualAddress(base.evaluate(&gpr));
                let size = match load {
                    Load::Byte => 1,
                    Load::Halfword => 2,
                    Load::SignedWord => 4,
                };
                if !address.is_kseg0() || address.0 & (size - 1) != 0 {
                    return None;
                }
                let physical = address.direct_physical(true)?;
                layout.range(physical, size as usize)?;
                let line = cache.hit(address, physical)?;
                gpr[out] = match load {
                    Load::Byte => u64::from(line.read::<1>(physical)[0]),
                    Load::Halfword => u64::from(u16::from_be_bytes(line.read(physical))),
                    Load::SignedWord => i32::from_be_bytes(line.read(physical)) as i64 as u64,
                };
            }
        }
    }
    Some(gpr)
}

// One decoded body per run request. The branch word participates in
// the last load interlock. The store slot is decoded live on every entry.
#[derive(Default)]
pub(super) struct Cache {
    words: Vec<u32>,
    body: Vec<Operation>,
    waits: u64,
}

impl Machine {
    pub(super) fn run_store_loop(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        cache: &mut Cache,
    ) -> Option<u64> {
        let start = self.cpu.pc;
        // Four to 22 body instructions, plus the branch and its slot.
        let bytes = edge.branch_pc.0.checked_sub(start.0)?;
        if start != edge.resume_pc
            || self.cpu.delay_slot.is_some()
            || !(16..=MAX_BODY_WORDS as u64 * 4).contains(&bytes)
            || !start.is_kseg0()
            || request.stop_at.is_some()
        {
            return None;
        }
        let slot = VirtualAddress(edge.branch_pc.0.checked_add(4)?);
        if !slot.is_kseg0() {
            return None;
        }
        let store = self.cached_kernel_instruction(slot)?;
        if store >> 26 != 0x29 {
            return None;
        }
        let now = self.cpu.time;
        let cop0 = self.cop0.as_ref()?;
        // The store touches RAM. Even VI reads that cannot interrupt
        // the CPU can change page timing and must run in order.
        let limit = self
            .device_deadline
            .min(cop0.next_timer_tick(now))
            .min(request.event_at.map_or(u64::MAX, |at| at.ticks()));
        let room = limit.saturating_sub(now.ticks() + 1);
        let budget = request.instruction_budget - retired;
        if room.min(budget) < 64
            || self.cpu_stall?.count_writeback.is_some()
            || self.devices.is_some()
            || self.rsp_or_dma_active()
            || self.rsp_lead.covers(now)
            || self.rdp_output_deferred()
            || self.mi_repeat_active()
            || self.mi_upper_active()
            || cop0.watch_lo & 3 != 0
        {
            return None;
        }
        let Action::Store {
            source,
            base,
            displacement,
            width: DataWidth::Halfword,
        } = IntegerOp::lower(store, Some(cop0))?.0
        else {
            return None;
        };
        let mut live = [0; MAX_BODY_WORDS + 1];
        let words = &mut live[..=bytes as usize / 4];
        self.cached_kernel_words(start, words)?;
        let (&branch, instructions) = words.split_last()?;
        let Action::Branch {
            condition,
            take_when_true,
            likely: false,
            link: false,
            displacement: offset,
        } = IntegerOp::lower(branch, Some(cop0))?.0
        else {
            return None;
        };
        if i64::from(offset) * 4 + bytes as i64 + 4 != 0 {
            return None;
        }
        // Kernel KSEG0 fixes the lowering mode. The cache holds no live
        // operands, addresses or data. Each iteration checks those anew.
        if cache.words != words {
            // Each hit has the same successor instruction on every lap.
            let mut body = Vec::with_capacity(instructions.len());
            let mut producer = None::<poll::Producer>;
            let mut waits = 0;
            for &word in instructions {
                if let Some(p) = producer.take() {
                    waits += u64::from(p.internal_wait(word));
                }
                body.push(match IntegerOp::lower(word, Some(cop0))?.0 {
                    Action::Write { output, expression } if output != 0 => {
                        Operation::Write(output, expression)
                    }
                    Action::Load {
                        output,
                        base,
                        displacement: 0,
                        width,
                        unsigned,
                    } if output != 0 => {
                        producer = Some(poll::Producer::Load(output));
                        let load = match (width, unsigned) {
                            (DataWidth::Byte, true) => Load::Byte,
                            (DataWidth::Halfword, true) => Load::Halfword,
                            (DataWidth::Word, false) => Load::SignedWord,
                            _ => return None,
                        };
                        Operation::Read(output, base, load)
                    }
                    _ => return None,
                });
            }
            if let Some(p) = producer {
                waits += u64::from(p.internal_wait(branch));
            }

            cache.words.clear();
            cache.words.extend_from_slice(words);
            cache.body = body;
            cache.waits = waits;
        }
        let waits = cache.waits;
        let length = bytes / 4 + 2;
        let layout = self.rdram_map();
        let mut count = 0;
        let mut elapsed = 0;
        let mut pending = 0;
        while budget - count >= length && room - elapsed >= u64::from(pending) + length + waits {
            let Some(gpr) = evaluate(&cache.body, self, layout) else {
                break;
            };
            let addr = VirtualAddress(
                base.evaluate(&gpr)
                    .wrapping_add_signed(i64::from(displacement)),
            );
            let Some(physical) = addr.kseg1_physical() else {
                break;
            };
            if !physical.0.is_multiple_of(2) {
                break;
            }
            let Some(range) = layout.range(physical, 2) else {
                break;
            };
            let taken = (condition.evaluate(&gpr) != 0) == take_when_true;
            // KSEG1 bypasses cached aliases, even dirty ones. Publish
            // hidden bits and row changes just as an ordinary SH does.
            self.ram[range.clone()].copy_from_slice(&(source.evaluate(&gpr) as u16).to_be_bytes());
            self.finish_uncached_store(range);
            self.cpu.gpr = gpr;
            count += length;
            elapsed += length + waits + u64::from(pending);
            pending = self.store_buffer.post(now.ticks() + elapsed - 1, 2);
            if !taken {
                self.cpu.pc = VirtualAddress(slot.0 + 4);
                break;
            }
        }
        if count == 0 {
            return None;
        }
        self.cop0
            .as_mut()
            .unwrap()
            .advance_without_timer(now, count);
        self.cpu.time = crate::GuestTime::from_ticks(now.ticks() + elapsed);
        self.stall_ticks_skipped += elapsed - count;
        // Only earlier admissions have been paid. Leave the last
        // store's debt for the normal boundary and stall checks.
        let stall = self.cpu_stall.as_mut().unwrap();
        stall.pending = pending;
        stall.cop1_result = None;
        Some(count)
    }
}

#[cfg(test)]
mod tests;
