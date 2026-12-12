// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{rsp_divider::Divider, sp_memory::SpLocalMemory};
use sha2::{Digest, Sha256};

#[inline]
fn signed_lanes(bytes: &[u8; 16]) -> [i16; 8] {
    let (pairs, []) = bytes.as_chunks::<2>() else {
        unreachable!("a vector contains eight halfwords")
    };
    let pairs: &[[u8; 2]; 8] = pairs.try_into().expect("eight lanes");
    pairs.map(i16::from_be_bytes)
}

#[inline]
fn vector_from_lanes(lanes: [i16; 8]) -> [u8; 16] {
    lanes
        .map(i16::to_be_bytes)
        .as_flattened()
        .try_into()
        .expect("sixteen vector bytes")
}

#[inline(never)]
fn accumulate_high_product(
    left: [i16; 8],
    right: [i16; 8],
    high: &mut [u8; 16],
    middle: &mut [u8; 16],
) -> [u8; 16] {
    let prior_high = signed_lanes(high);
    let prior_middle = signed_lanes(middle);
    let upper: [i32; 8] = std::array::from_fn(|lane| {
        let prior = (i32::from(prior_high[lane]) << 16) | i32::from(prior_middle[lane] as u16);
        let product = i32::from(left[lane]) * i32::from(right[lane]);
        prior.wrapping_add(product)
    });
    *high = vector_from_lanes(upper.map(|lane| (lane >> 16) as i16));
    *middle = vector_from_lanes(upper.map(|lane| lane as i16));
    vector_from_lanes(upper.map(|lane| lane.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16))
}

struct ElementSelector {
    lane_mask: usize,
    element_bits: usize,
}

impl ElementSelector {
    fn new(element: usize) -> Self {
        // Each routed bit comes from either the lane or the element field.
        // Lane 0 gives the fixed bits. Lane 7 sets every lane-dependent bit.
        let element_bits = VectorUnit::source_lane(element, 0);
        Self {
            lane_mask: VectorUnit::source_lane(element, 7) ^ element_bits,
            element_bits,
        }
    }

    fn lane(&self, lane: usize) -> usize {
        (lane & self.lane_mask) | self.element_bits
    }
}

#[derive(Clone, Default)]
pub(crate) struct VectorUnit {
    registers: [[u8; 16]; 32],
    // High, middle, then low accumulator slices, each in vector lane order.
    accumulator: [[u8; 16]; 3],
    vco: u16,
    vcc: u16,
    vce: u8,
    divider: Divider,
}

impl VectorUnit {
    pub(crate) fn read_control(&self, register: usize) -> u32 {
        let flags = match register & 3 {
            0 => self.vco,
            1 => self.vcc,
            _ => u16::from(self.vce),
        };
        flags as i16 as i32 as u32
    }

    pub(crate) fn write_control(&mut self, register: usize, value: u32) {
        match register & 3 {
            0 => self.vco = value as u16,
            1 => self.vcc = value as u16,
            _ => self.vce = value as u8,
        }
    }

    pub(crate) fn read_scalar(&self, register: usize, byte: usize) -> u32 {
        let vector = &self.registers[register];
        i16::from_be_bytes([vector[byte], vector[(byte + 1) & 15]]) as i32 as u32
    }

    pub(crate) fn write_scalar(&mut self, register: usize, byte: usize, value: u32) {
        let vector = &mut self.registers[register];
        let [high, low] = (value as u16).to_be_bytes();
        vector[byte] = high;
        if byte < 15 {
            vector[byte + 1] = low;
        }
    }

    pub(crate) fn load_bytes(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
        width: usize,
    ) {
        let count = width.min(16 - first);
        for (index, byte) in self.registers[register][first..first + count]
            .iter_mut()
            .enumerate()
        {
            *byte = memory.read_dmem::<1>(address.wrapping_add(index as u32))[0];
        }
    }

    pub(crate) fn store_bytes(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
        width: usize,
    ) {
        let vector = &self.registers[register];
        let bytes: [u8; 16] = std::array::from_fn(|index| vector[(first + index) & 15]);
        memory.write_dmem(address, &bytes[..width]);
    }

    pub(crate) fn load_sized<const WIDTH: usize>(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
    ) {
        if let Some(target) = self.registers[register].get_mut(first..first + WIDTH)
            && let Some(source) = memory.contiguous_dmem::<WIDTH>(address)
        {
            target.copy_from_slice(source);
            return;
        }
        self.load_bytes(memory, register, first, address, WIDTH);
    }

    pub(crate) fn store_sized<const WIDTH: usize>(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
    ) {
        if let Some(source) = self.registers[register].get(first..first + WIDTH)
            && let Some(target) = memory.contiguous_dmem_mut::<WIDTH>(address)
        {
            target.copy_from_slice(source);
            return;
        }
        self.store_bytes(memory, register, first, address, WIDTH);
    }

    pub(crate) fn load_quad(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
        right: bool,
    ) {
        let offset = (address & 15) as usize;
        let (start, first, count) = if right {
            let count = offset.saturating_sub(element);
            (address & !15, 16 - count, count)
        } else {
            (address, element, 16 - offset)
        };
        self.load_bytes(memory, register, first, start, count);
    }

    pub(crate) fn store_quad(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
        right: bool,
    ) {
        let offset = (address & 15) as usize;
        let (start, first, count) = if right {
            (address & !15, element + 16 - offset, offset)
        } else {
            (address, element, 16 - offset)
        };
        self.store_bytes(memory, register, first, start, count);
    }

    pub(crate) fn load_packed(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
        subtype: u32,
    ) {
        let start = address & !7;
        let offset = (address as usize & 7).wrapping_sub(element);
        let shift = if subtype == 6 { 8 } else { 7 };
        let stride = if subtype == 8 { 2 } else { 1 };
        for lane in 0..8 {
            let index = (offset.wrapping_add(lane * stride) & 15) as u32;
            let [value] = memory.read_dmem(start.wrapping_add(index));
            let byte = 2 * lane;
            self.registers[register][byte..byte + 2]
                .copy_from_slice(&(u16::from(value) << shift).to_be_bytes());
        }
    }

    pub(crate) fn store_packed(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
        shift_by_seven: bool,
    ) {
        let vector = &self.registers[register];
        let bytes: [u8; 8] = std::array::from_fn(|index| {
            let selected = (element + index) & 15;
            let byte = 2 * (selected & 7);
            let lane = u16::from_be_bytes([vector[byte], vector[byte + 1]]);
            let shift = 8 - usize::from(shift_by_seven ^ (selected >= 8));
            (lane >> shift) as u8
        });
        memory.write_dmem(address, &bytes);
    }

    pub(crate) fn store_half_vector(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let vector = &self.registers[register];
        let start = address & !7;
        let offset = address & 7;
        for lane in 0..8 {
            let byte = element + 2 * lane;
            let pair = u16::from_be_bytes([vector[byte & 15], vector[(byte + 1) & 15]]);
            let index = (offset + 2 * lane as u32) & 15;
            memory.write_dmem(start.wrapping_add(index), &[(pair >> 7) as u8]);
        }
    }

    pub(crate) fn load_fractional(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let window = memory.read_dmem::<16>(address & !7);
        let offset = address as usize & 7;
        let mut unpacked = [0; 16];
        for (lane, advance) in [0, 4, 8, 12, 8, 12, 0, 4].into_iter().enumerate() {
            // The first temporary lane adds the selector, the other lanes subtract it.
            // Unverified for lane 0: the pinned hardware fixture cannot
            // distinguish adding from subtracting, and paraLLEl-RSP subtracts.
            let index = if lane == 0 {
                offset + element
            } else {
                (offset + advance).wrapping_sub(element)
            } & 15;
            unpacked[2 * lane..2 * lane + 2]
                .copy_from_slice(&(u16::from(window[index]) << 7).to_be_bytes());
        }
        let end = (element + 8).min(16);
        self.registers[register][element..end].copy_from_slice(&unpacked[element..end]);
    }

    pub(crate) fn store_fractional(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let first_lane = match element {
            0 | 15 => Some(0),
            1 => Some(6),
            4 => Some(1),
            5 => Some(7),
            8 => Some(4),
            11 => Some(3),
            12 => Some(5),
            _ => None,
        };
        let vector = &self.registers[register];
        let start = address & !7;
        let offset = address & 7;
        for index in 0..4 {
            let value = first_lane.map_or(0, |first| {
                let lane = (first & 4) | ((first + index) & 3);
                let byte = 2 * lane;
                let pair = u16::from_be_bytes([vector[byte], vector[byte + 1]]);
                (pair >> 7) as u8
            });
            let destination = (offset + 4 * index as u32) & 15;
            memory.write_dmem(start.wrapping_add(destination), &[value]);
        }
    }

    pub(crate) fn load_transposed(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let register_group = register & !7;
        let window = memory.read_dmem::<16>(address & !7);
        let offset = element + (address as usize & 8);
        for lane in 0..8 {
            let target = register_group + ((element / 2 + lane) & 7);
            let byte = 2 * lane;
            self.registers[target][byte..byte + 2].copy_from_slice(&[
                window[(offset + byte) & 15],
                window[(offset + byte + 1) & 15],
            ]);
        }
    }

    pub(crate) fn store_transposed(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let register_group = register & !7;
        let element = element & !1;
        let lane_offset = 16 - element;
        let address_offset = lane_offset + (address as usize & 7);
        let mut window = [0; 16];
        for index in 0..8 {
            let source = &self.registers[register_group + index];
            let byte = (lane_offset + 2 * index) & 15;
            let destination = (address_offset + 2 * index) & 15;
            window[destination] = source[byte];
            window[(destination + 1) & 15] = source[byte + 1];
        }
        memory.write_dmem(address & !7, &window);
    }

    pub(crate) fn store_whole(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        element: usize,
        address: u32,
    ) {
        let first = (element + 16 - (address as usize & 7)) & 15;
        self.store_bytes(memory, register, first, address & !7, 16);
    }

    pub(crate) fn execute(&mut self, word: u32) -> bool {
        let function = word & 63;
        let element = ((word >> 21) & 15) as usize;
        let vd = ((word >> 6) & 31) as usize;
        let vs = ((word >> 11) & 31) as usize;
        let vt = ((word >> 16) & 31) as usize;
        let value = match function {
            0x00 | 0x01 | 0x08 | 0x09 => self.multiply_fraction(function, element, vs, vt),
            0x02 | 0x0a => self.round_accumulator(function == 0x0a, element, vs, vt),
            0x03 | 0x0b => self.quantize(function, element, vs, vt),
            0x07 => self.multiply_high::<false>(element, vs, vt),
            0x0f => self.multiply_high::<true>(element, vs, vt),
            0x04..=0x06 | 0x0c..=0x0e => self.multiply_partial(function, element, vs, vt),
            0x10 | 0x11 | 0x14 | 0x15 => self.add_sub(function, element, vs, vt),
            0x12 | 0x16..=0x1c | 0x1e | 0x1f | 0x2e | 0x2f | 0x38..=0x3e => {
                self.write_low_sum(element, vs, vt);
                [0; 16]
            }
            0x13 => self.apply_sign(element, vs, vt),
            0x1d => match element {
                8..=10 => self.accumulator[element - 8],
                _ => [0; 16],
            },
            0x20..=0x23 | 0x27 => self.select(function, element, vs, vt),
            0x24 => self.clip_low(element, vs, vt),
            0x25 | 0x26 => self.clip_signed(element, vs, vt, function == 0x25),
            0x28..=0x2d => {
                let left = &self.registers[vs];
                let right = &self.registers[vt];
                let result = std::array::from_fn(|byte| {
                    let selected_lane = Self::source_lane(element, byte / 2);
                    let a = left[byte];
                    let b = right[2 * selected_lane + byte % 2];
                    match function {
                        0x28 => a & b,
                        0x29 => !(a & b),
                        0x2a => a | b,
                        0x2b => !(a | b),
                        0x2c => a ^ b,
                        0x2d => !(a ^ b),
                        _ => unreachable!("qualified vector boolean function"),
                    }
                });
                self.accumulator[2] = result;
                result
            }
            0x30..=0x36 => {
                let source = &self.registers[vt];
                let routed: [u8; 16] = std::array::from_fn(|byte| {
                    source[2 * Self::source_lane(element, byte / 2) + byte % 2]
                });
                let byte = 2 * (vs & 7);
                let mut result = self.registers[vd];
                if function == 0x33 {
                    result[byte..byte + 2].copy_from_slice(&routed[byte..byte + 2]);
                } else {
                    // The scalar operand uses the raw lane selector. ACC_LO uses routing.
                    let scalar = 2 * (element & 7);
                    let operand = u16::from_be_bytes([source[scalar], source[scalar + 1]]);
                    let output = self.divider.execute(function, operand);
                    result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
                }
                self.accumulator[2] = routed;
                result
            }
            0x37 | 0x3f => return true,
            _ => return false,
        };
        self.registers[vd] = value;
        true
    }

    fn source_lane(element: usize, lane: usize) -> usize {
        match element {
            0 | 1 => lane,
            2 | 3 => (lane & !1) | (element & 1),
            4..=7 => (lane & !3) | (element & 3),
            _ => element & 7,
        }
    }

    fn write_low_sum(&mut self, element: usize, vs: usize, vt: usize) {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = u16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = u16::from_be_bytes([right[selected], right[selected + 1]]);
            self.accumulator[2][byte..byte + 2].copy_from_slice(&a.wrapping_add(b).to_be_bytes());
        }
    }

    fn multiply_fraction(
        &mut self,
        function: u32,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> [u8; 16] {
        let accumulate = function & 8 != 0;
        let unsigned_result = function & 1 != 0;
        let selector = ElementSelector::new(element);
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * selector.lane(lane);
            let a = i64::from(i16::from_be_bytes([left[byte], left[byte + 1]]));
            let b = i64::from(i16::from_be_bytes([right[selected], right[selected + 1]]));
            let initial = if accumulate {
                Self::read_accumulator_lane(&self.accumulator, byte)
            } else {
                0x8000 // VMULF/VMULU round once when seeding the accumulator.
            };
            let accumulator = Self::wrap_accumulator(initial + 2 * a * b);
            Self::write_accumulator_lane(&mut self.accumulator, byte, accumulator);

            let middle = accumulator >> 16;
            let output = if unsigned_result {
                // The unsigned destination maps positive signed-range overflow to 0xffff.
                match middle {
                    ..0 => 0,
                    0..=0x7fff => middle as u16,
                    _ => u16::MAX,
                }
            } else {
                middle.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as u16
            };
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        result
    }

    fn quantize(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let accumulator = if function == 0x03 {
                let selected = 2 * Self::source_lane(element, lane);
                let a = i64::from(i16::from_be_bytes([left[byte], left[byte + 1]]));
                let b = i64::from(i16::from_be_bytes([right[selected], right[selected + 1]]));
                let product = a * b;
                (product + 31 * i64::from(product < 0)) << 16
            } else {
                let prior = Self::read_accumulator_lane(&self.accumulator, byte);
                // If bit 21 is clear, move the upper part toward zero by 32.
                // Positive values below 64 already occupy the zero bin.
                let adjustment = if prior & (1 << 21) != 0 {
                    0
                } else if prior < 0 {
                    1 << 21
                } else if prior >= 1 << 22 {
                    -(1 << 21)
                } else {
                    0
                };
                prior + adjustment
            };
            Self::write_accumulator_lane(&mut self.accumulator, byte, accumulator);
            let output = (accumulator >> 17).clamp(i64::from(i16::MIN), i64::from(i16::MAX));
            result[byte..byte + 2].copy_from_slice(&(output as u16 & 0xfff0).to_be_bytes());
        }
        result
    }

    fn multiply_partial(
        &mut self,
        function: u32,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> [u8; 16] {
        let accumulate = function & 8 != 0;
        let format = function & 7;
        let selector = ElementSelector::new(element);
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * selector.lane(lane);
            let a = u16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = u16::from_be_bytes([right[selected], right[selected + 1]]);
            let product = match format {
                0x04 => (i64::from(a) * i64::from(b)) >> 16,
                0x05 => i64::from(a as i16) * i64::from(b),
                0x06 => i64::from(a) * i64::from(b as i16),
                _ => unreachable!("qualified vector partial product"),
            };
            let accumulator = if accumulate {
                let prior = Self::read_accumulator_lane(&self.accumulator, byte);
                Self::wrap_accumulator(prior + product)
            } else {
                product
            };
            let middle = accumulator >> 16;
            let output = if matches!(format, 0x04 | 0x06) {
                // The low slice is valid when the high slice sign extends the middle.
                if middle < i64::from(i16::MIN) {
                    0
                } else if middle > i64::from(i16::MAX) {
                    u16::MAX
                } else {
                    accumulator as u16
                }
            } else {
                middle.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as u16
            };
            Self::write_accumulator_lane(&mut self.accumulator, byte, accumulator);
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        result
    }

    fn multiply_high<const ACCUMULATE: bool>(
        &mut self,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let [high, middle, low] = &mut self.accumulator;
        if ACCUMULATE && !(2..8).contains(&element) {
            let right = if element < 2 {
                signed_lanes(right)
            } else {
                let byte = 2 * (element & 7);
                [i16::from_be_bytes([right[byte], right[byte + 1]]); 8]
            };
            return accumulate_high_product(signed_lanes(left), right, high, middle);
        }
        let selector = ElementSelector::new(element);
        let mut result = [0; 16];
        if !ACCUMULATE {
            *low = [0; 16];
        }
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * selector.lane(lane);
            let a = i16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = i16::from_be_bytes([right[selected], right[selected + 1]]);
            let product = i32::from(a) * i32::from(b);
            // The product starts at bit 16, so it cannot carry out of ACC_LO.
            let upper = if ACCUMULATE {
                let prior = i32::from_be_bytes([
                    high[byte],
                    high[byte + 1],
                    middle[byte],
                    middle[byte + 1],
                ]);
                prior.wrapping_add(product)
            } else {
                product
            };
            let [hi0, hi1, mi0, mi1] = upper.to_be_bytes();
            high[byte..byte + 2].copy_from_slice(&[hi0, hi1]);
            middle[byte..byte + 2].copy_from_slice(&[mi0, mi1]);
            let output = upper.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        result
    }

    fn round_accumulator(
        &mut self,
        negative: bool,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> [u8; 16] {
        let source = &self.registers[vt];
        // The encoded VS field selects a shift without reading a register.
        let shift = (vs & 1) * 16;
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let prior = Self::read_accumulator_lane(&self.accumulator, byte);
            let accumulator = if (prior < 0) == negative {
                let selected = 2 * Self::source_lane(element, lane);
                let operand = i16::from_be_bytes([source[selected], source[selected + 1]]);
                Self::wrap_accumulator(prior + (i64::from(operand) << shift))
            } else {
                prior
            };
            Self::write_accumulator_lane(&mut self.accumulator, byte, accumulator);
            let output = (accumulator >> 16).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as u16;
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        result
    }

    fn wrap_accumulator(value: i64) -> i64 {
        // Discard bits above bit 47 and sign-extend the stored value.
        (value << 16) >> 16
    }

    fn read_accumulator_lane(accumulator: &[[u8; 16]; 3], byte: usize) -> i64 {
        let [high, middle, low] = accumulator;
        i64::from_be_bytes([
            high[byte],
            high[byte + 1],
            middle[byte],
            middle[byte + 1],
            low[byte],
            low[byte + 1],
            0,
            0,
        ]) >> 16
    }

    fn write_accumulator_lane(accumulator: &mut [[u8; 16]; 3], byte: usize, lane: i64) {
        let [_, _, hi0, hi1, mid0, mid1, lo0, lo1] = lane.to_be_bytes();
        accumulator[0][byte..byte + 2].copy_from_slice(&[hi0, hi1]);
        accumulator[1][byte..byte + 2].copy_from_slice(&[mid0, mid1]);
        accumulator[2][byte..byte + 2].copy_from_slice(&[lo0, lo1]);
    }

    fn add_sub(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let incoming = self.vco;
        let mut outgoing = 0;
        let mut accumulator = [0; 16];
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = u16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = u16::from_be_bytes([right[selected], right[selected + 1]]);
            let (raw, output) = match function {
                0x14 => {
                    let (sum, carry) = a.overflowing_add(b);
                    outgoing |= u16::from(carry) << lane;
                    (sum, sum)
                }
                0x15 => {
                    let (difference, borrow) = a.overflowing_sub(b);
                    outgoing |= u16::from(borrow) << lane;
                    outgoing |= u16::from(difference != 0) << (lane + 8);
                    (difference, difference)
                }
                0x10 | 0x11 => {
                    let a = i32::from(a as i16);
                    let b = i32::from(b as i16);
                    let carry_or_borrow = i32::from((incoming >> lane) & 1);
                    let wide = if function == 0x10 {
                        a + b + carry_or_borrow
                    } else {
                        a - b - carry_or_borrow
                    };
                    (
                        wide as u16,
                        wide.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as u16,
                    )
                }
                _ => unreachable!("qualified vector add or subtract function"),
            };
            accumulator[byte..byte + 2].copy_from_slice(&raw.to_be_bytes());
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        self.vco = outgoing;
        self.accumulator[2] = accumulator;
        result
    }

    fn apply_sign(&mut self, element: usize, vs: usize, vt: usize) -> [u8; 16] {
        let signs = &self.registers[vs];
        let values = &self.registers[vt];
        let mut result = [0; 16];
        let mut accumulator = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = i32::from(i16::from_be_bytes([signs[byte], signs[byte + 1]]));
            let b = i32::from(i16::from_be_bytes([values[selected], values[selected + 1]]));
            let raw = a.signum() * b;
            let output = raw.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as u16;
            accumulator[byte..byte + 2].copy_from_slice(&(raw as u16).to_be_bytes());
            result[byte..byte + 2].copy_from_slice(&output.to_be_bytes());
        }
        self.accumulator[2] = accumulator;
        result
    }

    fn select(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut condition = 0;
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = i16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = i16::from_be_bytes([right[selected], right[selected + 1]]);
            let high = self.vco & (1 << (lane + 8)) != 0;
            let low = self.vco & (1 << lane) != 0;
            let take_left = match function {
                0x20 => a < b || (a == b && high && low),    // VLT
                0x21 => a == b && !high,                     // VEQ
                0x22 => a != b || high,                      // VNE
                0x23 => a > b || (a == b && !(high && low)), // VGE
                0x27 => self.vcc & (1 << lane) != 0,         // VMRG
                _ => unreachable!("qualified vector comparison or merge"),
            };
            condition |= u16::from(take_left) << lane;
            let value = if take_left { a } else { b };
            result[byte..byte + 2].copy_from_slice(&value.to_be_bytes());
        }
        if function != 0x27 {
            self.vcc = condition;
        }
        self.vco = 0;
        self.accumulator[2] = result;
        result
    }

    fn clip_low(&mut self, element: usize, vs: usize, vt: usize) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut condition = self.vcc;
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = u16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = u16::from_be_bytes([right[selected], right[selected + 1]]);
            let low_bit = 1u16 << lane;
            let high_bit = low_bit << 8;
            let opposite_sign = self.vco & low_bit != 0;
            let (condition_bit, limit) = if opposite_sign {
                (low_bit, b.wrapping_neg())
            } else {
                (high_bit, b)
            };

            if self.vco & high_bit == 0 {
                let accept_limit = if opposite_sign {
                    let (sum, carry) = a.overflowing_add(b);
                    if self.vce & (1 << lane) != 0 {
                        sum == 0 || !carry
                    } else {
                        sum == 0 && !carry
                    }
                } else {
                    a >= b
                };
                if accept_limit {
                    condition |= condition_bit;
                } else {
                    condition &= !condition_bit;
                }
            }
            let selected = if condition & condition_bit != 0 {
                limit
            } else {
                a
            };
            result[byte..byte + 2].copy_from_slice(&selected.to_be_bytes());
        }
        self.vcc = condition;
        self.vco = 0;
        self.vce = 0;
        self.accumulator[2] = result;
        result
    }

    fn clip_signed(
        &mut self,
        element: usize,
        vs: usize,
        vt: usize,
        twos_complement: bool,
    ) -> [u8; 16] {
        let left = &self.registers[vs];
        let right = &self.registers[vt];
        let mut condition = 0;
        let mut carry = 0;
        let mut extension = 0;
        let mut result = [0; 16];
        for lane in 0..8 {
            let byte = 2 * lane;
            let selected = 2 * Self::source_lane(element, lane);
            let a = i16::from_be_bytes([left[byte], left[byte + 1]]);
            let b = i16::from_be_bytes([right[selected], right[selected + 1]]);
            let opposite_sign = (a ^ b) < 0;
            // A sum of opposite signs and a difference of equal signs fit in i16.
            let delta = if opposite_sign { a + b } else { a - b };
            let (high, low, limit) = if opposite_sign {
                if twos_complement {
                    (b < 0, delta <= 0, b.wrapping_neg())
                } else {
                    (b < 0, delta < 0, !b)
                }
            } else {
                (delta >= 0, b < 0, b)
            };
            condition |= u16::from(low) << lane;
            condition |= u16::from(high) << (lane + 8);
            if twos_complement {
                let extended_equal = opposite_sign && delta == -1;
                extension |= u8::from(extended_equal) << lane;
                carry |= u16::from(opposite_sign) << lane;
                carry |= u16::from(delta != 0 && !extended_equal) << (lane + 8);
            }

            let accept_limit = if opposite_sign { low } else { high };
            let selected = if accept_limit { limit } else { a };
            result[byte..byte + 2].copy_from_slice(&selected.to_be_bytes());
        }
        self.vcc = condition;
        self.vco = carry;
        self.vce = extension;
        self.accumulator[2] = result;
        result
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        for vector in &self.registers {
            hash.update(vector);
        }
        for slice in &self.accumulator {
            hash.update(slice);
        }
        hash.update(self.vco.to_be_bytes());
        hash.update(self.vcc.to_be_bytes());
        hash.update([self.vce]);
        self.divider.hash_state(hash);
    }
}

#[cfg(test)]
mod tests {
    use super::VectorUnit;

    #[test]
    fn high_product_accumulates_without_replacing_the_low_slice() {
        let mut vector = VectorUnit::default();
        vector.registers[1] = [0xff; 16];
        vector.registers[2] = [0xff; 16];
        // VMUDL seeds 0xfffe from the unsigned product 0xffff * 0xffff.
        assert!(vector.execute(0x4a02_0804));
        // VMADH accumulates (-1 * -1) into the upper slices.
        assert!(vector.execute(0x4a02_080f));
        assert_eq!(vector.accumulator[0], [0; 16]);
        assert_eq!(vector.accumulator[1], [0, 1].repeat(8).as_slice());
        assert_eq!(vector.accumulator[2], [0xff, 0xfe].repeat(8).as_slice());
        assert_eq!(vector.registers[0], [0, 1].repeat(8).as_slice());
        // VMUDH seeds the same upper slices and clears the previous low slice.
        assert!(vector.execute(0x4a02_0807));
        assert_eq!(vector.accumulator[2], [0; 16]);
        assert_eq!(vector.registers[0], [0, 1].repeat(8).as_slice());
    }

    #[test]
    fn high_product_direct_and_broadcast_wrap_saturate_and_preserve_low() {
        let bytes = |lanes: [u16; 8]| -> [u8; 16] {
            lanes
                .map(u16::to_be_bytes)
                .as_flattened()
                .try_into()
                .unwrap()
        };
        let mut initial = VectorUnit::default();
        initial.registers[1] = bytes([1, 0xfffd, 0x7fff, 0x8000, 4, 0xfffe, 0x7fff, 0x8000]);
        initial.registers[2] = bytes([0xfffe, 7, 0x7fff, 0x8000, 0xfffb, 123, 0xff80, 127]);
        initial.accumulator[0] = bytes([0, 0, 0x7fff, 0x7fff, 0x8000, 0x8000, 0xffff, 0]);
        initial.accumulator[1] = bytes([0, 3, 0xffff, 0, 0, 2, 0xffff, 0]);
        initial.accumulator[2] = [0xab, 0xcd].repeat(8).try_into().unwrap();

        // VMADH rotates through the upper 32 bits of its 48-bit accumulator.
        // VD aliases VS in direct mode and VT in broadcast mode.
        let mut direct = initial.clone();
        assert!(direct.execute(0x4a02_084f)); // VMADH v1, v1, v2[0]
        assert_eq!(
            direct.accumulator,
            [
                bytes([
                    0xffff, 0xffff, 0xbfff, 0xbfff, 0x7fff, 0x7fff, 0xffc0, 0xffc0
                ]),
                bytes([0xfffe, 0xffee, 0, 0, 0xffec, 0xff0c, 0x007f, 0x8000]),
                initial.accumulator[2],
            ]
        );
        assert_eq!(
            direct.registers[1],
            bytes([
                0xfffe, 0xffee, 0x8000, 0x8000, 0x7fff, 0x7fff, 0x8000, 0x8000
            ]),
        );

        let mut broadcast = initial.clone();
        assert!(broadcast.execute(0x4bc2_088f)); // VMADH v2, v1, v2[14]
        assert_eq!(
            broadcast.accumulator,
            [
                bytes([0xffff, 0, 0x7fc0, 0x803f, 0x7fff, 0x8000, 0xffc0, 0x0040]),
                bytes([0xff80, 0x0183, 0x007f, 0, 0xfe00, 0x0102, 0x007f, 0]),
                initial.accumulator[2],
            ]
        );
        assert_eq!(
            broadcast.registers[2],
            bytes([
                0xff80, 0x0183, 0x7fff, 0x8000, 0x7fff, 0x8000, 0x8000, 0x7fff
            ]),
        );
    }
}
