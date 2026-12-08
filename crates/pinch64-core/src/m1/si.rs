// SPDX-License-Identifier: GPL-3.0-or-later

mod eeprom;
mod joybus;

use crate::{GuestTime, PhysicalAddress};
use eeprom::Eeprom;

const PIF_RAM_ADDRESS: u32 = 0x1fc0_07c0;
const PIF_BYTES: usize = 64;

/// Joybus button bits and the two signed analog axes of controller port 1.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ControllerState {
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

impl ControllerState {
    fn reply(self) -> [u8; 4] {
        let [high, low] = self.buttons.to_be_bytes();
        [high, low, self.x as u8, self.y as u8]
    }
}

#[derive(Clone, Default)]
enum Joybus {
    #[default]
    Diagnostic,
    Cartridge(Option<Eeprom>),
}

#[derive(Clone)]
struct Transfer {
    due: GuestTime,
    bytes: [u8; PIF_BYTES],
    // A read commits to RDRAM; a write prepares the command packet in PIF RAM.
    rdram_destination: Option<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Si {
    dram: u32,
    pif: Option<[u8; PIF_BYTES]>,
    pending: Option<Transfer>,
    interrupt: bool,
    controller: ControllerState,
    sampled_at: Option<GuestTime>,
    joybus: Joybus,
}

impl Si {
    pub(crate) fn cartridge(contents: Option<Box<[u8]>>) -> Self {
        Self {
            joybus: Joybus::Cartridge(contents.map(Eeprom::new)),
            ..Self::default()
        }
    }

    pub(crate) fn eeprom_contents(&self) -> Option<&[u8]> {
        match &self.joybus {
            Joybus::Cartridge(Some(eeprom)) => Some(eeprom.contents()),
            _ => None,
        }
    }

    pub(crate) fn register(address: PhysicalAddress) -> Option<u32> {
        (address.0 & 0xfff0_0000 == 0x0480_0000).then_some(address.0 & 0x1f)
    }

    pub(crate) fn interrupt_pending(&self) -> bool {
        self.interrupt
    }

    pub(crate) fn encode_cartridge(&self, output: &mut Vec<u8>) {
        self.encode(output);
        let Joybus::Cartridge(eeprom) = &self.joybus else {
            unreachable!("cartridge SI uses cartridge Joybus")
        };
        output.push(u8::from(eeprom.is_some()));
        if let Some(eeprom) = eeprom {
            eeprom.encode(output);
        }
    }

    pub(crate) fn read(&self, register: u32) -> Option<u32> {
        match register {
            0 => Some(self.dram),
            0x18 => Some((u32::from(self.interrupt) << 12) | u32::from(self.pending.is_some())),
            _ => None,
        }
    }

    pub(crate) fn read_pif_word(&self, physical: PhysicalAddress) -> Option<u32> {
        if self.pending.is_some() || physical.0 & 0xfff0_0000 != 0x1fc0_0000 {
            return None;
        }
        let offset = (physical.0 & 0x7ff).checked_sub(PIF_RAM_ADDRESS & 0x7ff)? as usize;
        let word = self.pif.as_ref()?.get(offset..offset + 4)?;
        Some(u32::from_be_bytes(word.try_into().ok()?))
    }

    pub(crate) fn write(&mut self, register: u32, value: u32, time: GuestTime, ram: &[u8]) -> bool {
        match register {
            0 if self.pending.is_none() => self.dram = value & 0x00ff_ffff,
            0x04 | 0x10 if value & 0x7fc == PIF_RAM_ADDRESS & 0x7fc => {
                let Some(due) = time.checked_next().and_then(GuestTime::checked_next) else {
                    return false;
                };
                let start = self.dram as usize;
                if self.pending.is_some() || !start.is_multiple_of(8) {
                    return false;
                }
                let Some(window) = ram.get(start..start + PIF_BYTES) else {
                    return false;
                };
                self.pending = if register == 0x10 {
                    let bytes: [u8; PIF_BYTES] = window.try_into().expect("PIF window length");
                    let valid_packet = match &self.joybus {
                        Joybus::Diagnostic => bytes[..3] == [1, 4, 1] && bytes[7] == 0xfe,
                        Joybus::Cartridge(_) => joybus::packets(&bytes).is_some(),
                    };
                    if !valid_packet || bytes[63] != 1 {
                        return false;
                    }
                    Some(Transfer {
                        due,
                        bytes,
                        rdram_destination: None,
                    })
                } else {
                    let Some(mut bytes) = self.pif else {
                        return false;
                    };
                    if !self.exchange(&mut bytes, time) {
                        return false;
                    }
                    Some(Transfer {
                        due,
                        bytes,
                        rdram_destination: Some(start),
                    })
                };
            }
            0x18 => self.interrupt = false,
            _ => return false,
        }
        true
    }

    pub(crate) fn advance(&mut self, time: GuestTime, ram: &mut [u8]) {
        if let Joybus::Cartridge(Some(eeprom)) = &mut self.joybus {
            eeprom.advance(time);
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|transfer| transfer.due <= time)
        {
            let mut transfer = self.pending.take().expect("due SI DMA");
            if let Some(start) = transfer.rdram_destination {
                ram[start..start + PIF_BYTES].copy_from_slice(&transfer.bytes);
                self.dram = (start + PIF_BYTES - 4) as u32;
            } else {
                transfer.bytes[63] = 0;
            }
            self.pif = Some(transfer.bytes);
            self.interrupt = true;
        }
    }

    pub(super) fn set_controller(&mut self, state: ControllerState) {
        self.controller = state;
    }

    pub(super) fn last_sample(&self) -> Option<GuestTime> {
        self.sampled_at
    }

    fn exchange(&mut self, frame: &mut [u8; PIF_BYTES], time: GuestTime) -> bool {
        let Joybus::Cartridge(eeprom) = &mut self.joybus else {
            frame[3..7].copy_from_slice(&self.controller.reply());
            self.sampled_at = Some(time);
            return true;
        };

        let packets = joybus::packets(frame).expect("prepared cartridge Joybus packet");
        for (channel, window) in packets.into_iter().enumerate().rev() {
            let Some(window) = window else { continue };
            let packet = &mut frame[window];
            packet[1] &= 0x3f;
            match channel {
                0 if packet[2] == 1 => {
                    packet[3..].copy_from_slice(&self.controller.reply());
                    self.sampled_at = Some(time);
                }
                0 => packet[3..].copy_from_slice(&[0x05, 0x00, 0x02]),
                joybus::EEPROM_CHANNEL => {
                    if let Some(eeprom) = eeprom {
                        if !eeprom.exchange(packet, time) {
                            return false;
                        }
                    } else {
                        packet[1] |= 0x80;
                    }
                }
                _ => packet[1] |= 0x80,
            }
        }
        true
    }
}

impl Si {
    pub(super) const MAX_ENCODED: usize = 4 + 1 + 4 + 1 + 8 + 1 + PIF_BYTES + 1 + 8 + PIF_BYTES + 4;

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.extend(self.dram.to_be_bytes());
        output.push(u8::from(self.interrupt));
        output.extend(self.controller.buttons.to_be_bytes());
        output.extend([self.controller.x as u8, self.controller.y as u8]);
        output.push(u8::from(self.sampled_at.is_some()));
        if let Some(time) = self.sampled_at {
            output.extend(time.retired().to_be_bytes());
        }
        output.push(u8::from(self.pif.is_some()));
        if let Some(pif) = self.pif {
            output.extend(pif);
        }
        match &self.pending {
            None => output.push(0),
            Some(transfer) => {
                output.push(if transfer.rdram_destination.is_some() {
                    2
                } else {
                    1
                });
                output.extend(transfer.due.retired().to_be_bytes());
                output.extend(transfer.bytes);
                if let Some(address) = transfer.rdram_destination {
                    output.extend((address as u32).to_be_bytes());
                }
            }
        }
    }

    pub(super) fn decode(reader: &mut super::codec::Reader<'_>, time: GuestTime) -> Option<Self> {
        let dram = reader.u32()?;
        if dram > 0xff_ffff {
            return None;
        }
        let interrupt = reader.flag()?;
        let controller = ControllerState {
            buttons: reader.u16()?,
            x: reader.byte()? as i8,
            y: reader.byte()? as i8,
        };
        let sampled_at = if reader.flag()? {
            let sample = GuestTime::from_retired(reader.u64()?);
            if sample >= time {
                return None;
            }
            Some(sample)
        } else {
            None
        };
        let pif = if reader.flag()? {
            let bytes: [u8; PIF_BYTES] = reader.bytes()?;
            if bytes[..3] != [1, 4, 1] || bytes[7] != 0xfe || bytes[63] != 0 {
                return None;
            }
            Some(bytes)
        } else {
            None
        };
        let tag = reader.byte()?;
        let pending = match tag {
            0 => None,
            1 | 2 => {
                let due = GuestTime::from_retired(reader.u64()?);
                let bytes: [u8; PIF_BYTES] = reader.bytes()?;
                if Some(due) != time.checked_next()
                    || bytes[..3] != [1, 4, 1]
                    || bytes[7] != 0xfe
                    || bytes[63] != u8::from(tag == 1)
                {
                    return None;
                }
                let start = dram as usize;
                if !start.is_multiple_of(8) || start > crate::Machine::BASE_RDRAM_BYTES - PIF_BYTES
                {
                    return None;
                }
                let rdram_destination = if tag == 2 {
                    let address = reader.u32()? as usize;
                    let mut configured = pif?;
                    configured[3..7].copy_from_slice(&bytes[3..7]);
                    if address != start
                        || sampled_at.and_then(GuestTime::checked_next) != Some(time)
                        || configured != bytes
                    {
                        return None;
                    }
                    Some(address)
                } else {
                    None
                };
                Some(Transfer {
                    due,
                    bytes,
                    rdram_destination,
                })
            }
            _ => return None,
        };
        Some(Self {
            dram,
            pif,
            pending,
            interrupt,
            controller,
            sampled_at,
            joybus: Joybus::Diagnostic,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{GuestTime, Si};
    use crate::m1::codec::Reader;

    #[test]
    fn pending_read_requires_the_issued_sample_and_programmed_destination() {
        let mut ram = vec![0; 128];
        ram[..3].copy_from_slice(&[1, 4, 1]);
        ram[7] = 0xfe;
        ram[63] = 1;
        let mut si = Si::default();
        assert!(si.write(0x10, 0x7c0, GuestTime::from_retired(0), &ram));
        si.advance(GuestTime::from_retired(2), &mut ram);
        assert!(si.write(0, 64, GuestTime::from_retired(3), &ram));
        assert!(si.write(0x04, 0x7c0, GuestTime::from_retired(4), &ram));
        let time = GuestTime::from_retired(5);
        let can_decode = |state: &Si| {
            let mut bytes = Vec::new();
            state.encode(&mut bytes);
            Si::decode(&mut Reader::new(&bytes), time).is_some()
        };
        assert!(can_decode(&si));
        let mut altered = si.clone();
        altered.sampled_at = None;
        assert!(!can_decode(&altered));
        let mut altered = si.clone();
        altered.pif = None;
        assert!(!can_decode(&altered));
        si.pending.as_mut().unwrap().rdram_destination = Some(72);
        assert!(!can_decode(&si));
    }
}
