// SPDX-License-Identifier: GPL-3.0-or-later

//! Execute short integer loops ending in a cached byte or uncached halfword or doubleword store.
//! Decode only resident instructions after observing a taken backedge.
//! Each iteration may read resident data and dirty a resident byte without replacing a line.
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
    let cache = machine.dcache.as_ref();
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
                if !layout.contains_cached_address(physical, size as usize) {
                    return None;
                }
                let line = cache?.hit(address, physical)?;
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

// One decoded body per run request. Include the immediate successor
// of the body (store or branch) for the final load interlock.
#[derive(Default)]
pub(super) struct Cache {
    words: Vec<u32>,
    body: Vec<Operation>,
    waits: u64,
}

pub(super) enum StorePath {
    CachedByte,
    Uncached,
}

impl Machine {
    // Reject unrelated slots before leaving resident execution. This
    // only inspects the live instruction cache. Check again at dispatch
    // before reading the body or relying on any operand.
    pub(super) fn store_loop_path(&self, edge: DelaySlot, slot_word: u32) -> Option<StorePath> {
        // Up to 22 operations, an optional pre-branch store, branch and slot.
        let bytes = edge.branch_pc.0.checked_sub(edge.resume_pc.0)?;
        if !(12..=(MAX_BODY_WORDS as u64 + 1) * 4).contains(&bytes) {
            return None;
        }
        match slot_word >> 26 {
            0x29 if (16..=MAX_BODY_WORDS as u64 * 4).contains(&bytes) => Some(StorePath::Uncached),
            0x09 => {
                let last = VirtualAddress(edge.branch_pc.0 - 4);
                match self.cached_kernel_instruction(last)? >> 26 {
                    0x28 => Some(StorePath::CachedByte),
                    0x29 if bytes >= 20 => Some(StorePath::Uncached),
                    0x3f => Some(StorePath::Uncached),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn run_store_loop(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        cache: &mut Cache,
    ) -> Option<u64> {
        let start = self.cpu.pc;
        if start != edge.resume_pc
            || self.cpu.delay_slot.is_some()
            || !start.is_kseg0()
            || request.stop_at.is_some()
        {
            return None;
        }
        let slot = VirtualAddress(edge.branch_pc.0.checked_add(4)?);
        if !slot.is_kseg0() {
            return None;
        }
        let slot_word = self.cached_kernel_instruction(slot)?;
        match self.store_loop_path(edge, slot_word)? {
            StorePath::CachedByte => {
                self.run_store_body::<true>(request, retired, edge, cache, slot_word)
            }
            StorePath::Uncached => {
                self.run_store_body::<false>(request, retired, edge, cache, slot_word)
            }
        }
    }

    // Select the cache path once per backedge. Keeping the two store paths
    // in one inner loop slows down the existing uncached fills.
    #[inline(always)]
    fn run_store_body<const CACHED_BYTE: bool>(
        &mut self,
        request: &RunRequest,
        retired: u64,
        edge: DelaySlot,
        cache: &mut Cache,
        slot_word: u32,
    ) -> Option<u64> {
        let start = self.cpu.pc;
        let bytes = edge.branch_pc.0 - start.0;
        let slot = VirtualAddress(edge.branch_pc.0 + 4);
        let now = self.cpu.time;
        let cop0 = self.cop0.as_ref()?;
        // An uncached store touches RAM. Even VI reads that cannot interrupt
        // the CPU can change page timing and must run in order.
        let limit = self
            .device_deadlines
            .next
            .min(cop0.next_timer_tick(now))
            .min(request.event_at.map_or(u64::MAX, |at| at.ticks()));
        let room = limit.saturating_sub(now.ticks() + 1);
        let budget = request.instruction_budget - retired;
        // Screen by the cost of two laps before decoding. Short loops
        // can still batch between successive VI reads. The per-lap
        // check below includes interlocks and actual store waits.
        let length = bytes / 4 + 2;
        if room.min(budget) < 2 * length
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
        let mut live = [0; MAX_BODY_WORDS + 2];
        let words = &mut live[..=bytes as usize / 4];
        self.cached_kernel_words(start, words)?;
        let (&branch, instructions) = words.split_last()?;
        let (instructions, store, update) = if slot_word >> 26 == 0x09 {
            let (&store, body) = instructions.split_last()?;
            let Action::Write { output, expression } = IntegerOp::lower(slot_word, Some(cop0))?.0
            else {
                return None;
            };
            if output == 0 {
                return None;
            }
            (body, store, Some((output, expression)))
        } else {
            (instructions, slot_word, None)
        };
        let Action::Store {
            source,
            base,
            displacement,
            width,
        } = IntegerOp::lower(store, Some(cop0))?.0
        else {
            return None;
        };
        let size = match width {
            DataWidth::Byte if CACHED_BYTE && update.is_some() => 1,
            DataWidth::Halfword if !CACHED_BYTE => 2,
            DataWidth::Doubleword if !CACHED_BYTE => 8,
            _ => return None,
        };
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
        let key = &words[..=instructions.len()];
        if cache.words != key {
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
                waits += u64::from(p.internal_wait(key[instructions.len()]));
            }

            cache.words.clear();
            cache.words.extend_from_slice(key);
            cache.body = body;
            cache.waits = waits;
        }
        let waits = cache.waits;
        let layout = self.rdram_map();
        let mut count = 0;
        let mut elapsed = 0;
        let mut pending = 0;
        while budget - count >= length && room - elapsed >= u64::from(pending) + length + waits {
            let Some(mut gpr) = evaluate(&cache.body, self, layout) else {
                break;
            };
            let addr = VirtualAddress(
                base.evaluate(&gpr)
                    .wrapping_add_signed(i64::from(displacement)),
            );
            let Some(physical) = (if CACHED_BYTE {
                addr.direct_physical(true).filter(|_| addr.is_kseg0())
            } else {
                addr.kseg1_physical()
            }) else {
                break;
            };
            if !physical.0.is_multiple_of(size as u32) {
                break;
            }
            let taken = (condition.evaluate(&gpr) != 0) == take_when_true;
            let next = elapsed + length + waits + u64::from(pending);
            if CACHED_BYTE {
                // SB is followed by a branch, so there is no store interlock.
                // A later iteration may load the byte we dirty here.
                if !layout.contains_cached_address(physical, size) {
                    break;
                }
                let Some(line) = self
                    .dcache
                    .as_mut()
                    .and_then(|cache| cache.hit_mut(addr, physical))
                else {
                    break;
                };
                line.write(physical, &[source.evaluate(&gpr) as u8]);
                elapsed = next;
            } else {
                let Some(range) = layout.range(physical, size) else {
                    break;
                };
                if update.is_some() {
                    // The store issues two ticks earlier. Its admission debt must fit
                    // before the branch. Sample both operands before the slot.
                    let mut buffer = self.store_buffer;
                    let wait = buffer.post(now.ticks() + next - 3, size);
                    if u64::from(wait) > room - next {
                        break;
                    }
                    self.store_buffer = buffer;
                    elapsed = next + u64::from(wait);
                } else {
                    pending = self.store_buffer.post(now.ticks() + next - 1, size);
                    elapsed = next;
                }
                // KSEG1 bypasses cached aliases, even dirty ones. Publish
                // hidden bits and row changes just as an ordinary store does.
                let value = source.evaluate(&gpr);
                let destination = &mut self.ram[range.clone()];
                if size == 2 {
                    destination.copy_from_slice(&(value as u16).to_be_bytes());
                } else {
                    destination.copy_from_slice(&value.to_be_bytes());
                }
                self.finish_uncached_store(range);
            }
            if let Some((out, expression)) = &update {
                gpr[*out] = expression.evaluate(&gpr);
            }
            self.cpu.gpr = gpr;
            count += length;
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
        // Only a delay-slot store can leave outstanding admission debt.
        let stall = self.cpu_stall.as_mut().unwrap();
        stall.pending = pending;
        stall.cop1_result = None;
        Some(count)
    }
}

#[cfg(test)]
mod tests;
