// SPDX-License-Identifier: GPL-3.0-or-later

//! A second RSP with memory of its own.

use super::{GraphicsTask, RdramBytes};
use crate::{
    dp::DmaSpan,
    hidden_rdram::WRITTEN_PAGE_BYTES as PAGE,
    rsp::{Blocks, DpcPort},
    sp_memory::{BANK_BYTES, SpLocalMemory},
};
use std::ops::ControlFlow;

/// Words after which a task counts as endless. The console's RSP takes about
/// an eighth of a second for them, and no game draws at such a rate.
const MOST_WORDS: u64 = 8_000_000;
/// Words between two looks at [`MOST_WORDS`].
const WORDS_AT_ONCE: u64 = 1 << 20;

const DPC_ADDRESS: u32 = 0x00ff_fff8;
/// DPC_STATUS: ready for commands, and XBUS.
const CBUF_READY: u32 = 1 << 7;
const XBUS: u32 = 1;

/// The last row of a transfer, just after it has landed in DMEM. A row that
/// touches the end of DMEM is not shown.
pub struct LoadedRow<'a> {
    /// All of DMEM, which the observer may change.
    pub dmem: &'a mut [u8; BANK_BYTES],
    /// Where the row begins in it.
    pub start: usize,
    pub bytes: usize,
    /// Where the row began in RDRAM.
    pub address: u32,
    /// The RSP's scalar registers.
    pub registers: &'a [u32; 32],
}

/// What a task did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsTaskRun {
    /// Every word that it gave the RDP, in order.
    pub commands: Vec<u32>,
    /// Words that the RSP ran.
    pub words: u64,
    /// Whether the DPC took its commands from DMEM at the end.
    pub xbus: bool,
}

/// Runs [`GraphicsTask`]s. It compiles busy code, so keep it from one task to
/// the next.
#[derive(Default)]
pub struct GraphicsTaskRunner {
    blocks: Blocks,
    ram: Vec<u8>,
    /// The pages of `ram` that hold what the task has there.
    present: Vec<bool>,
}

impl GraphicsTaskRunner {
    /// Run `task` from its start to its end and leave it as it was. `observe`
    /// sees each transfer into DMEM before the RSP goes on, and can end the
    /// run. Returns `None` then, and for a task that does not end.
    pub fn run(
        &mut self,
        task: &GraphicsTask,
        mut observe: impl FnMut(LoadedRow<'_>) -> ControlFlow<()>,
    ) -> Option<GraphicsTaskRun> {
        #[cfg(feature = "native-rsp")]
        self.blocks.set_enabled(true);
        let mut rsp = task.rsp.clone();
        self.ram.resize(task.rdram.len(), 0);
        self.present.clear();
        self.present.resize(task.rdram.len().div_ceil(PAGE), false);
        let mut port = Port {
            ram: View {
                ram: &mut self.ram,
                present: &mut self.present,
                from: &task.rdram,
                patches: &task.patches,
            },
            commands: Vec::new(),
            start: 0,
            end: 0,
            xbus: task.xbus,
        };
        let mut words = 0;
        loop {
            for (address, bytes, _) in rsp.dma_spans().into_iter().flatten() {
                let start = (address & DPC_ADDRESS) as usize;
                port.ram.need(start, start + bytes as usize);
            }
            while let Some(landing) = rsp.finish_dma_to_landing(port.ram.ram) {
                let (dmem, registers) = rsp.dmem_and_registers();
                let row = LoadedRow {
                    dmem,
                    start: landing.dmem,
                    bytes: landing.bytes,
                    address: landing.address,
                    registers,
                };
                if observe(row).is_break() {
                    return None;
                }
            }
            if rsp.halted() {
                break;
            }
            if words >= MOST_WORDS {
                return None;
            }
            words += rsp.run_untimed(WORDS_AT_ONCE, &mut self.blocks);
            // The next word is a BREAK or moves to or from a device.
            words += 1;
            rsp.step_untimed(&mut port).ok()?;
        }
        Some(GraphicsTaskRun {
            commands: port.commands,
            words,
            xbus: port.xbus,
        })
    }
}

/// RDRAM for one run. Most of it is never touched, so a page is copied when
/// something first needs it.
struct View<'a> {
    ram: &'a mut [u8],
    present: &'a mut [bool],
    from: &'a [u8],
    patches: &'a [RdramBytes],
}

impl View<'_> {
    fn need(&mut self, start: usize, end: usize) {
        let end = end.min(self.from.len());
        for page in start / PAGE..end.div_ceil(PAGE) {
            if std::mem::replace(&mut self.present[page], true) {
                continue;
            }
            let range = page * PAGE..((page + 1) * PAGE).min(self.from.len());
            self.ram[range.clone()].copy_from_slice(&self.from[range.clone()]);
            for patch in self.patches {
                let start = range.start.max(patch.offset);
                let end = range.end.min(patch.offset + patch.bytes.len());
                if start < end {
                    self.ram[start..end]
                        .copy_from_slice(&patch.bytes[start - patch.offset..end - patch.offset]);
                }
            }
        }
    }
}

/// A DPC that is always ready and keeps the commands.
struct Port<'a> {
    ram: View<'a>,
    commands: Vec<u32>,
    start: u32,
    end: u32,
    xbus: bool,
}

impl Port<'_> {
    fn take_commands(&mut self, end: u32, dmem: &SpLocalMemory) {
        while self.end < end {
            let at = self.end as usize;
            let source = if self.xbus {
                &dmem.bytes()[at % BANK_BYTES..BANK_BYTES]
            } else {
                self.ram.need(at, end as usize);
                self.ram.ram.get(at..).unwrap_or_default()
            };
            let bytes = source.len().min(end as usize - at);
            if bytes == 0 {
                break;
            }
            let (words, _) = source[..bytes].as_chunks();
            self.commands
                .extend(words.iter().copied().map(u32::from_be_bytes));
            self.end += bytes as u32;
        }
        self.end = end;
    }
}

impl DpcPort for Port<'_> {
    fn read(&mut self, register: u32) -> Option<u32> {
        Some(match register {
            0x0 => self.start,
            0x4 | 0x8 => self.end,
            0xc => CBUF_READY | if self.xbus { XBUS } else { 0 },
            _ => 0,
        })
    }

    fn write(
        &mut self,
        register: u32,
        value: u32,
        dmem: &SpLocalMemory,
        _: [Option<DmaSpan>; 2],
    ) -> bool {
        match register {
            0x0 => {
                self.start = value & DPC_ADDRESS;
                self.end = self.start;
            }
            0x4 => self.take_commands(value & DPC_ADDRESS, dmem),
            0xc => match value & 3 {
                1 => self.xbus = false,
                2 => self.xbus = true,
                _ => {}
            },
            _ => {}
        }
        true
    }

    fn refuse_dma(&mut self, _: DmaSpan) -> bool {
        false
    }

    fn dma_started(&mut self, _: u32) {}

    fn output_pending(&self) -> bool {
        false
    }
}
