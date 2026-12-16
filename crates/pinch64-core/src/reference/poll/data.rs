// SPDX-License-Identifier: GPL-3.0-or-later

use super::Stamp;
use crate::{
    Access, Machine, PhysicalAddress, VirtualAddress, dcache::DataLine, integer_ir::DataWidth,
};

// Shadow only the resident lines touched by a poll. Reused stack slots can
// change between calls even when the final dirty line is byte-for-byte equal.
struct Shadow<'a> {
    base: PhysicalAddress,
    live: &'a DataLine,
    copy: DataLine,
    touched: u8,
    reserved: u8,
}

#[derive(Default)]
pub(super) struct Lines<'a> {
    pub(super) stamp: Option<Stamp>,
    slots: [Option<Shadow<'a>>; 16],
}

impl<'a> Lines<'a> {
    pub(super) fn unchanged(&self) -> bool {
        self.slots
            .iter()
            .flatten()
            .all(|line| *line.live == line.copy)
    }

    pub(super) fn load(
        &mut self,
        machine: &'a Machine,
        address: VirtualAddress,
        width: DataWidth,
        unsigned: bool,
    ) -> Option<u64> {
        match (width, unsigned) {
            (DataWidth::Halfword, true) => {
                let (line, p) = self.line(machine, address, Access::Load, 2, false)?;
                Some(u64::from(u16::from_be_bytes(line.read(p))))
            }
            (DataWidth::Word, false) => {
                let (line, p) = self.line(machine, address, Access::Load, 4, false)?;
                Some(i32::from_be_bytes(line.read(p)) as i64 as u64)
            }
            (DataWidth::Doubleword, _) => {
                let (line, p) = self.line(machine, address, Access::Load, 8, false)?;
                Some(u64::from_be_bytes(line.read(p)))
            }
            _ => None,
        }
    }

    pub(super) fn store(
        &mut self,
        machine: &'a Machine,
        address: VirtualAddress,
        width: DataWidth,
        value: u64,
        timestamp: Option<[u64; 3]>,
    ) -> Option<()> {
        let size = match width {
            DataWidth::Word => 4,
            DataWidth::Doubleword if timestamp.is_none() => 8,
            _ => return None,
        };
        let (line, physical) =
            self.line(machine, address, Access::Store, size, timestamp.is_some())?;
        if let Some(offset) = timestamp {
            if self.stamp.is_some() {
                return None;
            }
            machine.dcache.as_ref()?.dirty_hit(address, physical)?;
            self.stamp = Some(Stamp {
                address,
                physical,
                offset,
            });
        } else {
            line.write(physical, &value.to_be_bytes()[8 - size as usize..]);
        }
        Some(())
    }

    fn line(
        &mut self,
        machine: &'a Machine,
        address: VirtualAddress,
        access: Access,
        width: u64,
        timestamp: bool,
    ) -> Option<(&mut DataLine, PhysicalAddress)> {
        if !address.is_kseg0() || !address.0.is_multiple_of(width) {
            return None;
        }
        let physical = address.direct_physical(true)?;
        if physical.0 as usize >= machine.ram.len()
            || machine.cop0.as_ref()?.watch_matches(physical, access)
        {
            return None;
        }
        // Only direct KSEG0 is admitted, so each physical line has one
        // virtual index. A conflicting tag cannot also hit the live cache.
        let key = PhysicalAddress(physical.0 & !(crate::dcache::LINE_BYTES as u32 - 1));
        for slot in &mut self.slots {
            if slot.is_none() {
                let line = machine.dcache.as_ref()?.hit(address, physical)?;
                *slot = Some(Shadow {
                    base: key,
                    live: line,
                    copy: *line,
                    touched: 0,
                    reserved: 0,
                });
            }
            let shadow = slot.as_mut()?;
            if shadow.base == key {
                // One bit per word. Even an earlier load would see the
                // preceding iteration's timestamp next time around.
                let mask = (if width == 8 { 3 } else { 1 }) << ((physical.0 - key.0) / 4);
                if shadow.reserved & mask != 0 || timestamp && shadow.touched & mask != 0 {
                    return None;
                }
                if timestamp {
                    shadow.reserved = mask;
                }
                shadow.touched |= mask;
                return Some((&mut shadow.copy, physical));
            }
        }
        None
    }
}
