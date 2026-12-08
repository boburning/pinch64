// SPDX-License-Identifier: GPL-3.0-or-later

/// Bytes of Controller Pak memory: 32 KiB of battery-backed SRAM.
pub const CONTROLLER_PAK_BYTES: usize = 32 * 1024;
const BLOCK_BYTES: usize = 32;
const ADDRESS_MASK: u16 = !0x1f;
const DATA_START: usize = 5;
const CRC_OFFSET: usize = DATA_START + BLOCK_BYTES;

#[derive(Clone)]
pub(super) struct ControllerPak {
    bytes: Box<[u8; CONTROLLER_PAK_BYTES]>,
    inserted: bool,
}

impl ControllerPak {
    pub(super) fn new(bytes: Box<[u8; CONTROLLER_PAK_BYTES]>) -> Self {
        Self {
            bytes,
            inserted: true,
        }
    }

    pub(super) fn contents(&self) -> &[u8; CONTROLLER_PAK_BYTES] {
        &self.bytes
    }

    pub(super) fn status(&mut self) -> u8 {
        if std::mem::take(&mut self.inserted) {
            3
        } else {
            1
        }
    }

    /// Return whether the controller received a bad address checksum.
    pub(super) fn exchange(pak: Option<&mut Self>, packet: &mut [u8]) -> bool {
        let read = packet[2] == 2;
        let address = u16::from_be_bytes([packet[3], packet[4]]);
        let bad_address_crc = !valid_address_crc(address);
        let ready = pak.filter(|pak| !pak.inserted && !bad_address_crc);
        let absent = ready.is_none();
        let offset = usize::from(address & ADDRESS_MASK);
        let block = ready.and_then(|pak| pak.bytes.get_mut(offset..offset + BLOCK_BYTES));
        let has_crc = packet.len() > CRC_OFFSET;
        let end = packet.len().min(CRC_OFFSET);
        let data = &mut packet[DATA_START..end];
        if read {
            if let Some(block) = block {
                data.copy_from_slice(&block[..data.len()]);
            } else {
                data.fill(0);
            }
        } else if let Some(block) = block {
            block.copy_from_slice(data);
        }
        if has_crc {
            let crc = data_crc(data);
            packet[CRC_OFFSET] = if absent { !crc } else { crc };
        }
        bad_address_crc
    }

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        output.push(u8::from(self.inserted));
        output.extend(self.bytes.as_slice());
    }
}

// The aligned address and its five-bit suffix form one polynomial codeword.
fn valid_address_crc(mut codeword: u16) -> bool {
    for shift in (0..11).rev() {
        if codeword & (0x20 << shift) != 0 {
            codeword ^= 0x35 << shift;
        }
    }
    codeword == 0
}

fn data_crc(bytes: &[u8]) -> u8 {
    let mut crc = 0;
    for byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            let high_bit = crc & 0x80 != 0;
            crc <<= 1;
            if high_bit {
                crc ^= 0x85;
            }
        }
    }
    crc
}
