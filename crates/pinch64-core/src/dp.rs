// SPDX-License-Identifier: GPL-3.0-or-later

//! RDP command interface (DPC) registers and command DMA.
//!
//! Register behavior follows N64brew "Reality Display Processor/Interface",
//! revision 5765 (<https://n64brew.dev/wiki/Reality_Display_Processor/Interface?oldid=5765>).
//! Writing DPC_START latches a pending start. Writing DPC_END either extends the
//! current or last transfer (no start pending), starts the pending transfer (idle),
//! or marks the end pending behind the running one. DPC_CURRENT follows the fetch
//! and equals DPC_END once a transfer finishes. FREEZE suspends the DMA without
//! blocking register writes. Command lengths follow N64brew "Reality Display
//! Processor/Commands", revision 5947, as in the `pinch64-rdp` fixtures.
//!
//! Timing model: command DMA and execution take no guest time. A transfer runs to
//! its end within the register write that allows it, and a SYNC_FULL raises the MI
//! DP interrupt at that same boundary. This is a modeling simplification, not a
//! hardware timing claim. PIPE_BUSY follows its documented span (from the start of
//! a transfer, even an empty one, until SYNC_FULL). The per-command and DMA activity bits
//! (GCLK, TMEM_BUSY, CMD_BUSY, CBUF_READY, DMA_BUSY) read 0 because the modeled
//! work has already finished. Counter reads, writes to DPC_CURRENT or the counters,
//! SET_FLUSH, simultaneous set/clear requests, and an END below CURRENT (incremental)
//! or below START (new transfer) have no qualified behavior and stop as unsupported
//! accesses. Counter clears are accepted without a visible effect.
//!
//! Framed commands are captured for the host renderer, like AI PCM capture. The
//! capture never stalls the guest: past its host budget it is marked incomplete.
//! Draining it does not change guest state or the state digest.

/// Host budget for captured commands between drains, in 64-bit command words.
/// One pass over the 8 MiB RDRAM expansion fits.
const CAPTURE_DOUBLEWORDS: usize = 1 << 20;

const ADDRESS_MASK: u32 = 0x00ff_fff8;
const SYNC_FULL: u32 = 0x29;

/// Command doublewords per opcode: triangles carry 4 edge doublewords plus 8
/// shade, 8 texture and 2 depth doublewords selected by opcode bits 2..0;
/// texture rectangles carry 2; all others 1.
fn command_doublewords(opcode: u32) -> usize {
    match opcode {
        0x08..=0x0f => {
            4 + usize::from(opcode & 4 != 0) * 8
                + usize::from(opcode & 2 != 0) * 8
                + usize::from(opcode & 1 != 0) * 2
        }
        0x24 | 0x25 => 2,
        _ => 1,
    }
}

/// One framed RDP command: two words per 64-bit command doubleword, high word first.
pub type RdpCommand = Box<[u32]>;

/// Commands the guest submitted since the previous drain, in submission order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdpCapture {
    pub commands: Vec<RdpCommand>,
    /// Later commands exceeded the host budget and were not captured. The guest
    /// consumed them normally; a renderer must not present this capture as complete.
    pub incomplete: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Cursor {
    start: u32,
    end: u32,
    current: u32,
    /// End of the running or last transfer; `end` may hold a pending value.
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
}

#[derive(Clone, Default)]
pub(crate) struct Dpc {
    cursor: Cursor,
    xbus: bool,
    freeze: bool,
    pipe_busy: bool,
    interrupt: bool,
    /// Words of a command whose remaining doublewords have not been fetched yet.
    partial: Vec<u32>,
    capture: RdpCapture,
    captured_doublewords: usize,
}

impl Dpc {
    /// The register offset for a physical address in the DPC window. The eight
    /// registers mirror every 0x20 bytes through 0x041F_FFFF.
    pub(crate) fn register(physical: u32) -> Option<u32> {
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
            | u32::from(self.pipe_busy) << 5
            | u32::from(self.cursor.end_pending) << 9
            | u32::from(self.cursor.start_pending) << 10
    }

    /// Applies a register write and runs the DMA it allows. `fetch` reads one
    /// command doubleword at an RDRAM address or, with `xbus`, a DMEM address.
    /// Returns `false` with no effect for an unsupported write or a transfer that
    /// would read outside the available memory.
    pub(crate) fn write(
        &mut self,
        register: u32,
        value: u32,
        mut fetch: impl FnMut(u32, bool) -> Option<[u8; 8]>,
    ) -> bool {
        let mut cursor = self.cursor;
        let (mut xbus, mut freeze) = (self.xbus, self.freeze);
        match register {
            0x00 => {
                cursor.start = value & ADDRESS_MASK;
                cursor.start_pending = true;
                // A transfer ending before its start is undocumented.
                if cursor.end_pending && cursor.end < cursor.start {
                    return false;
                }
            }
            0x04 => {
                cursor.end = value & ADDRESS_MASK;
                if !cursor.start_pending {
                    // Shrinking an incremental transfer below CURRENT is undocumented.
                    if cursor.end < cursor.current {
                        return false;
                    }
                    cursor.run_end = cursor.end;
                } else if cursor.end < cursor.start {
                    return false; // as above, for a new transfer
                } else if cursor.current < cursor.run_end || freeze {
                    cursor.end_pending = true;
                } else {
                    cursor.current = cursor.start;
                    cursor.run_end = cursor.end;
                    cursor.start_pending = false;
                    cursor.end_pending = false;
                }
            }
            0x0c => {
                // Bit 5 sets FLUSH, which has no qualified behavior here. Bits 9..6
                // clear cycle counters that this model does not keep and whose
                // reads stop as unsupported, so the clears have no visible effect.
                if value & 0x20 != 0 {
                    return false;
                }
                for (clear, set, bit) in [(1, 2, &mut xbus), (4, 8, &mut freeze)] {
                    match (value & clear != 0, value & set != 0) {
                        (true, true) => return false,
                        (true, false) => *bit = false,
                        (false, true) => *bit = true,
                        (false, false) => {}
                    }
                }
                // Bit 4 clears FLUSH, which this model never sets.
            }
            _ => return false,
        }
        // Read the whole transfer before any effect so a failing fetch leaves none.
        // The planned cursor also carries any pending transfer it promoted, even
        // one that fetches nothing.
        let mut data = Vec::new();
        if !freeze {
            while let Some(address) = cursor.next() {
                match fetch(address, xbus) {
                    Some(bytes) => data.push(bytes),
                    None => return false,
                }
            }
        }
        // PIPE_BUSY becomes 1 as soon as a transfer starts, including an empty one.
        if self.cursor.start_pending && !cursor.start_pending {
            self.pipe_busy = true;
        }
        self.cursor = cursor;
        self.xbus = xbus;
        self.freeze = freeze;
        for bytes in data {
            self.receive(bytes);
        }
        true
    }

    fn receive(&mut self, bytes: [u8; 8]) {
        self.pipe_busy = true;
        let [high, low] = [0, 4]
            .map(|at| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]));
        self.partial.extend([high, low]);
        let opcode = self.partial[0] >> 24 & 0x3f;
        let doublewords = command_doublewords(opcode);
        if self.partial.len() < doublewords * 2 {
            return;
        }
        let command = std::mem::take(&mut self.partial).into_boxed_slice();
        if opcode == SYNC_FULL {
            self.pipe_busy = false;
            self.interrupt = true;
        }
        if !self.capture.incomplete
            && self.captured_doublewords + doublewords <= CAPTURE_DOUBLEWORDS
        {
            self.captured_doublewords += doublewords;
            self.capture.commands.push(command);
        } else {
            self.capture.incomplete = true;
        }
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    /// MI_MODE ClearDP.
    pub(crate) fn clear_interrupt(&mut self) {
        self.interrupt = false;
    }

    fn take_capture(&mut self) -> RdpCapture {
        self.captured_doublewords = 0;
        std::mem::take(&mut self.capture)
    }

    /// Appends the guest-visible state to the cartridge fingerprint when it differs
    /// from reset. The host capture is excluded.
    pub(crate) fn hash_state(&self, hash: &mut sha2::Sha256) {
        use sha2::Digest;
        let c = &self.cursor;
        if *c == Cursor::default()
            && !(self.xbus || self.freeze || self.pipe_busy || self.interrupt)
            && self.partial.is_empty()
        {
            return;
        }
        hash.update(b"DPCS\0");
        for word in [c.start, c.end, c.current, c.run_end] {
            hash.update(word.to_be_bytes());
        }
        let flags = [
            c.start_pending,
            c.end_pending,
            self.xbus,
            self.freeze,
            self.pipe_busy,
            self.interrupt,
        ];
        let packed = flags
            .iter()
            .enumerate()
            .fold(0u8, |byte, (bit, &flag)| byte | u8::from(flag) << bit);
        hash.update([packed, self.partial.len() as u8]);
        for word in &self.partial {
            hash.update(word.to_be_bytes());
        }
    }
}

impl crate::Machine {
    /// Commands the guest submitted to the RDP since the previous call, in order.
    /// Draining does not change guest state or its digest. Returns `None` for a
    /// profile without the RDP command interface.
    pub fn take_rdp_commands(&mut self) -> Option<RdpCapture> {
        Some(self.dp.as_mut()?.take_capture())
    }
}
