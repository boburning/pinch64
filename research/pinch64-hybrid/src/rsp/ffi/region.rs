// SPDX-License-Identifier: GPL-3.0-or-later

//! Cranelift RSP regions adapted from #2040 at 35781b48. Keep the entry
//! and its allocation together. No guest value can supply a host address.

#![deny(unsafe_code)]

use super::{Burst, Ctx};
use std::collections::{BTreeMap, BTreeSet};

mod decode;
#[allow(unsafe_code)]
mod emit;
pub use emit::CompileError;
use emit::Operation;

const IMEM: usize = 4096;
const MAX_BLOCK: usize = 16;

/// Prepared code for an immutable image and a set of IMEM byte offsets.
/// The image includes branch destinations and delay slots. Preparing code
/// does not change a running machine or replace its interpreter.
pub struct Prepared {
    image: Box<[u8; IMEM]>,
    code: emit::CompiledRegion,
}

impl Prepared {
    /// Compile the blocks reachable from these aligned entry PCs. Register
    /// jumps can dispatch to any supplied entry. On failure the caller can
    /// continue with [`Burst::run`].
    pub fn compile(imem: &[u8; IMEM], entries: &[u16]) -> Result<Self, CompileError> {
        if !crate::rsp::supported() {
            return Err(CompileError::from("unsupported RSP host"));
        }
        if entries.is_empty() || entries.iter().any(|pc| pc & !0xffc != 0) {
            return Err(CompileError::from("expected aligned RSP entries in IMEM"));
        }
        let entries: BTreeSet<_> = entries.iter().copied().collect();
        let blocks = blocks(imem, &entries);
        let code = emit::CompiledRegion::compile(&entries, &blocks)?;
        Ok(Self {
            image: Box::new(*imem),
            code,
        })
    }

    pub(super) fn enter(&self, b: &mut Burst<'_>, c: &mut Ctx, words: u32) -> u32 {
        if words == 0 || c.slot != 0 || b.memory[IMEM..] != self.image[..] {
            return 0;
        }
        self.code.run(b, c, words)
    }
}

#[derive(Clone, Copy)]
enum Action {
    Operation(Operation),
    ReadSystem {
        output: u8,
        index: u8,
    },
    WriteControl {
        input: u8,
        destination: emit::Control,
    },
    Helper(u32),
}

struct Word {
    pc: u16,
    actions: Vec<Action>,
}

#[derive(Clone, Copy)]
enum End {
    Goto(u16),
    Branch { taken: u16, otherwise: u16 },
    Jump(u16),
    Register,
    Leave(u16),
}

struct Block {
    words: Vec<Word>,
    end: End,
    // End names the transfer. Its slot still belongs to the caller.
    open_slot: Option<u16>,
}

fn blocks(imem: &[u8; IMEM], entries: &BTreeSet<u16>) -> BTreeMap<u16, Block> {
    // A PC can also start a block when it occurs inside another one, even
    // as its delay slot. Each start is visited at most once.
    let mut blocks = BTreeMap::new();
    let mut open: Vec<_> = entries.iter().copied().collect();
    while let Some(pc) = open.pop() {
        if blocks.contains_key(&pc) {
            continue;
        }
        let block = block(imem, pc, entries);
        if block.open_slot.is_none() {
            match block.end {
                End::Goto(next) | End::Jump(next) => open.push(next),
                End::Branch { taken, otherwise } => open.extend([taken, otherwise]),
                End::Register | End::Leave(_) => {}
            }
        }
        blocks.insert(pc, block);
    }
    blocks
}

fn block(imem: &[u8; IMEM], mut pc: u16, entries: &BTreeSet<u16>) -> Block {
    let at = |pc: u16| {
        let at = usize::from(pc);
        let word = u32::from_be_bytes(imem[at..at + 4].try_into().unwrap());
        decode::effects(word, pc)
    };
    let mut words = Vec::new();
    let mut open_slot = None;
    let end = loop {
        // Share the suffix when several supplied entries are adjacent.
        // A transfer still owns its slot even if it is also an entry.
        if words.len() == MAX_BLOCK || !words.is_empty() && entries.contains(&pc) {
            break End::Goto(pc);
        }
        let Some((actions, transfer)) = at(pc) else {
            break End::Leave(pc);
        };
        words.push(Word { pc, actions });
        pc = (pc + 4) & 0xffc;
        if let Some(end) = transfer {
            if let Some((actions, None)) = at(pc) {
                words.push(Word { pc, actions });
            } else {
                open_slot = Some(pc);
            }
            break end;
        }
    };
    Block {
        words,
        end,
        open_slot,
    }
}
