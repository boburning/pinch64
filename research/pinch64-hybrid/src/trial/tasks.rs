// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiled code for the RSP programs that a game switches between, often
//! many times a second.

use super::Error;
use pinch64_hybrid::rsp::Prepared;
use pinch64_hybrid_machine::CartridgeCpu;
use std::collections::HashMap;

/// Programs to keep. A guest can change a word of its program each time, and
/// each one kept costs host memory. One commercial game had 62 in its first
/// twelve seconds.
const KEPT: usize = 256;

type Key = ([u8; 4096], u16);

/// By the image and the entry that the code was made for.
#[derive(Default)]
pub(crate) struct RspTasks {
    current: Option<Key>,
    /// All but the current one.
    pub(crate) others: HashMap<Key, Prepared>,
}

impl RspTasks {
    /// Sample between bounded requests, even on a long uninterrupted
    /// field. A short task can finish entirely in the interpreter.
    pub(crate) fn prepare(&mut self, cpu: &mut CartridgeCpu) -> Result<(), Error> {
        let Some((pc, image)) = cpu.running_rsp() else {
            return Ok(());
        };
        if self.current.as_ref().is_some_and(|(now, _)| now == image) {
            return Ok(());
        }
        let key = (*image, pc);
        let code = match self.others.remove(&key) {
            Some(code) => code,
            None => Prepared::compile(image, &[0, pc])?,
        };
        if self.others.len() == KEPT {
            self.others.clear();
        }
        let last = cpu.take_rsp_region();
        if let Some((key, code)) = self.current.replace(key).zip(last) {
            self.others.insert(key, code);
        }
        if !cpu.set_rsp_region(Some(code)) {
            return Err("cartridge refused the RSP region".into());
        }
        Ok(())
    }
}
