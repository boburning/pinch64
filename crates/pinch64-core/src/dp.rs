// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers and command DMA.
//!
//! Register behavior follows N64brew "Reality Display Processor/Interface",
//! revision 5765 (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>):
//! DPC_START latches a pending start; DPC_END either extends the current transfer
//! (incremental) or starts/queues the pending one; DPC_CURRENT follows the fetch;
//! DPC_STATUS exposes XBUS/FREEZE/FLUSH and the pending/busy bits. Command lengths
//! follow N64brew "Reality Display Processor/Commands", revision 5947.
//!
//! Timing model: command DMA and execution take no guest time. A transfer runs to
//! its end as soon as it may (unless frozen or the host queue is full), and a
//! SYNC_FULL raises the MI DP interrupt at that same boundary. This is a modeling
//! simplification, not a hardware timing claim; DMA_BUSY, CMD_BUSY, TMEM_BUSY and
//! CBUF_READY therefore read as 0, and the cycle counters are unsupported.
//!
//! Framed commands are queued for the host renderer. The queue is host output,
//! like captured audio: draining it does not change guest state or its digest.

use std::collections::VecDeque;

/// Host budget for framed commands awaiting the renderer, in 64-bit command words.
/// When full, the DMA stalls (DPC_CURRENT stops) until the host drains the queue.
pub(crate) const QUEUE_DOUBLEWORDS: usize = 1 << 16;

const ADDRESS_MASK: u32 = 0x00ff_fff8;
const SYNC_FULL: u8 = 0x29;

/// Command doublewords per opcode (Commands rev. 5947): triangles carry 4 edge
/// doublewords plus 8 shade, 8 texture and 2 depth ones per opcode bits 2..0;
/// texture rectangles carry 2; all others 1.
pub(crate) fn command_doublewords(opcode: u8) -> usize {
    match opcode & 0x3f {
        op @ 0x08..=0x0f => {
            4 + usize::from(op & 4 != 0) * 8 + usize::from(op & 2 != 0) * 8 + usize::from(op & 1 != 0) * 2
        }
        0x24 | 0x25 => 2,
        _ => 1,
    }
}

/// The DMA engine's position, separable from command framing so a transfer can be
/// planned before any effect.
#[derive(Clone, Copy, Default)]
struct Cursor {
    start: u32,
    end: u32,
    current: u32,
    run_end: u32,
    start_pending: bool,
    end_pending: bool,
}

impl Cursor {
    /// The next doubleword address to fetch, advancing past it, or `None` when idle.
    fn next(&mut self) -> Option<u32> {
        if self.current >= self.run_end && self.start_pending && self.end_pending {
            // The finished transfer gives way to the pending one.
            self.current = self.start;
            self.run_end = self.end;
            self.start_pending = false;
            self.end_pending = false;
        }
        (self.current < self.run_end).then(|| {
            let address = self.current;
            self.current += 8;
            address
        })
    }

    fn running(&self) -> bool {
        self.current < self.run_end
    }
}

#[derive(Clone, Default)]
pub(crate) struct Dpc {
    cursor: Cursor,
    xbus: bool,
    freeze: bool,
    flush: bool,
    pipe_busy: bool,
    interrupt: bool,
    /// Words of a command whose remaining doublewords have not been fetched yet.
    partial: Vec<u32>,
    queue: VecDeque<Box<[u32]>>,
    queued_doublewords: usize,
}

/// One framed RDP command: two words per 64-bit command doubleword, high word first.
pub type RdpCommand = Box<[u32]>;

impl Dpc {
    pub(crate) fn register(physical: u32) -> Option<u32> {
        // The eight registers mirror every 0x20 bytes through 0x041F_FFFF.
        (physical & 0xfff0_0000 == 0x0410_0000).then_some(physical & 0x1c)
    }

    pub(crate) fn read(&self, register: u32) -> Option<u32> {
        let cursor = &self.cursor;
        match register {
            0x00 => Some(cursor.start),
            0x04 => Some(cursor.end),
            0x08 => Some(cursor.current),
            0x0c => Some(self.status()),
            // DPC_CLOCK and the busy counters need cycle timing this model lacks.
            _ => None,
        }
    }

    fn status(&self) -> u32 {
        u32::from(self.xbus)
            | u32::from(self.freeze) << 1
            | u32::from(self.flush) << 2
            | u32::from(self.pipe_busy) << 3 // GCLK: PIPE_BUSY without RDRAM stalls
            | u32::from(self.pipe_busy) << 5
            | u32::from(self.cursor.end_pending) << 9
            | u32::from(self.cursor.start_pending) << 10
    }

    /// Applies a register write. `fetch` reads one command doubleword at an RDRAM or
    /// (when `xbus`) DMEM address. Returns `false`, with no effect, for an unsupported
    /// write or a transfer that would read outside the available memory.
    pub(crate) fn write(
        &mut self,
        register: u32,
        value: u32,
        mut fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
    ) -> bool {
        let mut next = self.clone_registers();
        match register {
            0x00 => {
                next.cursor.start = value & ADDRESS_MASK;
                next.cursor.start_pending = true;
            }
            0x04 => {
                next.cursor.end = value & ADDRESS_MASK;
                if !next.cursor.start_pending {
                    next.cursor.run_end = next.cursor.end; // incremental transfer
                } else if next.cursor.running() || next.freeze {
                    next.cursor.end_pending = true;
                } else {
                    next.cursor.current = next.cursor.start;
                    next.cursor.run_end = next.cursor.end;
                    next.cursor.start_pending = false;
                }
            }
            0x0c => {
                let pairs = [
                    (value & 1 != 0, value & 2 != 0, &mut next.xbus),
                    (value & 4 != 0, value & 8 != 0, &mut next.freeze),
                    (value & 0x10 != 0, value & 0x20 != 0, &mut next.flush),
                ];
                for (clear, set, bit) in pairs {
                    if clear && set {
                        return false; // simultaneous set and clear is undocumented
                    }
                    if clear {
                        *bit = false;
                    } else if set {
                        *bit = true;
                    }
                }
                // Terminating transfers with FLUSH is documented only loosely; keep
                // it unsupported rather than guess what is discarded.
                if next.flush {
                    return false;
                }
                // Bits 6..9 clear the unmodeled cycle counters; there is nothing to clear.
            }
            _ => return false,
        }
        // Plan the fetch on a copy so a failing read leaves no effect.
        let addresses = next.planned_fetches(self.queued_doublewords);
        let mut data = Vec::with_capacity(addresses.len());
        for address in &addresses {
            match fetch(*address, next.xbus) {
                Some(bytes) => data.push(bytes),
                None => return false,
            }
        }
        self.cursor = next.cursor;
        self.xbus = next.xbus;
        self.freeze = next.freeze;
        self.flush = next.flush;
        self.run_fetched(addresses.len(), &data);
        true
    }

    /// Resumes a transfer stalled on a full queue after the host drained it.
    pub(crate) fn resume(&mut self, mut fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>) {
        let addresses = self.planned_fetches(self.queued_doublewords);
        let mut data = Vec::with_capacity(addresses.len());
        for address in &addresses {
            match fetch(*address, self.xbus) {
                Some(bytes) => data.push(bytes),
                None => break, // leave the remainder for an explicit retry
            }
        }
        self.run_fetched(data.len(), &data);
    }

    fn clone_registers(&self) -> Dpc {
        Dpc {
            cursor: self.cursor,
            xbus: self.xbus,
            freeze: self.freeze,
            flush: self.flush,
            ..Dpc::default()
        }
    }

    fn planned_fetches(&self, queued: usize) -> Vec<u32> {
        let mut addresses = Vec::new();
        if self.freeze {
            return addresses;
        }
        let mut cursor = self.cursor;
        let budget = QUEUE_DOUBLEWORDS.saturating_sub(queued);
        while addresses.len() < budget
            && let Some(address) = cursor.next()
        {
            addresses.push(address);
        }
        addresses
    }

    fn run_fetched(&mut self, count: usize, data: &[[u8; 8]]) {
        for bytes in &data[..count] {
            let advanced = self.cursor.next();
            debug_assert!(advanced.is_some());
            self.partial
                .push(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
            self.partial
                .push(u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]));
            let opcode = (self.partial[0] >> 24) as u8 & 0x3f;
            if self.partial.len() == command_doublewords(opcode) * 2 {
                let words = std::mem::take(&mut self.partial).into_boxed_slice();
                self.queued_doublewords += words.len() / 2;
                if opcode == SYNC_FULL {
                    self.pipe_busy = false;
                    self.interrupt = true;
                } else {
                    self.pipe_busy = true;
                }
                self.queue.push_back(words);
            }
        }
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    /// MI_MODE ClearDP.
    pub(crate) fn clear_interrupt(&mut self) {
        self.interrupt = false;
    }

    pub(crate) fn take_commands(&mut self) -> Vec<RdpCommand> {
        self.queued_doublewords = 0;
        self.queue.drain(..).collect()
    }

    /// Guest-visible state for the canonical digest. The host queue is excluded.
    pub(crate) fn hash_state(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        let c = &self.cursor;
        hash.update(b"DPC\0");
        for word in [c.start, c.end, c.current, c.run_end] {
            hash.update(word.to_be_bytes());
        }
        hash.update([
            u8::from(c.start_pending),
            u8::from(c.end_pending),
            u8::from(self.xbus),
            u8::from(self.freeze),
            u8::from(self.flush),
            u8::from(self.pipe_busy),
            u8::from(self.interrupt),
            self.partial.len() as u8,
        ]);
        for word in &self.partial {
            hash.update(word.to_be_bytes());
        }
    }
}

impl crate::Machine {
    /// Framed RDP commands the guest has submitted since the last call, in order.
    /// Draining does not change guest state or its digest. A DMA that stalled on the
    /// host queue budget resumes here. Returns an empty list without a DPC.
    pub fn take_rdp_commands(&mut self) -> Vec<RdpCommand> {
        let layout = self.rdram_map();
        let (ram, rsp) = (&self.ram, self.rsp.as_ref());
        let Some(dp) = self.dp.as_mut() else {
            return Vec::new();
        };
        let commands = dp.take_commands();
        dp.resume(|address, xbus| {
            if xbus {
                rsp.map(|rsp| rsp.dmem_doubleword(address))
            } else {
                let range = layout.range(crate::PhysicalAddress(address), 8)?;
                ram[range].try_into().ok()
            }
        });
        commands
    }
}
