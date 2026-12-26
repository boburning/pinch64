// SPDX-License-Identifier: GPL-3.0-or-later

//! RSP vector unit state and computational instructions.
//!
//! Registers and accumulator slices keep their eight halfword lanes as host
//! integers, lane 0 first, so lane arithmetic compiles to host vector code.
//! Byte-addressed transfers, the state hash and snapshots use the guest's
//! big-endian byte order: lane `n` holds bytes `2n` (high) and `2n + 1`.

use crate::{rsp_divider::Divider, sp_memory::SpLocalMemory};
use sha2::{Digest, Sha256};

/// Eight halfword lanes, lane 0 first.
type Lanes = [u16; 8];

#[inline]
fn lane_bytes(lanes: &Lanes) -> [u8; 16] {
    lanes
        .map(u16::to_be_bytes)
        .as_flattened()
        .try_into()
        .expect("sixteen vector bytes")
}

#[inline]
fn bytes_lanes(bytes: &[u8; 16]) -> Lanes {
    let (pairs, []) = bytes.as_chunks::<2>() else {
        unreachable!("a vector contains eight halfwords")
    };
    let pairs: &[[u8; 2]; 8] = pairs.try_into().expect("eight lanes");
    pairs.map(u16::from_be_bytes)
}

#[inline]
fn signed(lanes: &Lanes) -> [i16; 8] {
    lanes.map(|lane| lane as i16)
}

#[inline]
fn saturate(value: i32) -> u16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as u16
}

// Lane helpers keep each operation in 16-bit lanes, with the 48-bit
// accumulator as three slices. Lane masks are all ones or all zeros. Written this way, a compiler can
// keep a whole register in one host vector register.

/// All ones when `condition` holds.
#[inline(always)]
fn all(condition: bool) -> u16 {
    u16::from(condition).wrapping_neg()
}

/// `yes` in the lanes `mask` selects, `no` in the others.
#[inline(always)]
fn choose(mask: Lanes, yes: Lanes, no: Lanes) -> Lanes {
    std::array::from_fn(|lane| yes[lane] & mask[lane] | no[lane] & !mask[lane])
}

/// One flag bit per lane mask, lane 0 in bit 0.
#[inline(always)]
fn flag_bits(masks: Lanes) -> u16 {
    let bits: Lanes = std::array::from_fn(|lane| masks[lane] & 1 << lane);
    bits.iter().fold(0, |flags, bit| flags | bit)
}

/// A lane mask for each of the low eight flag bits.
#[inline(always)]
fn flag_masks(flags: u16) -> Lanes {
    std::array::from_fn(|lane| all(flags & 1 << lane != 0))
}

/// Each lane's sign as a mask.
#[inline(always)]
fn negative(lanes: Lanes) -> Lanes {
    lanes.map(|lane| ((lane as i16) >> 15) as u16)
}

/// The low 16 bits of each lane product.
#[inline(always)]
fn product_low(left: Lanes, right: Lanes) -> Lanes {
    std::array::from_fn(|lane| left[lane].wrapping_mul(right[lane]))
}

/// The high 16 bits of each signed lane product.
#[inline(always)]
fn product_high(left: Lanes, right: Lanes) -> Lanes {
    std::array::from_fn(|lane| {
        ((i32::from(left[lane] as i16) * i32::from(right[lane] as i16)) >> 16) as u16
    })
}

/// The high 16 bits of each unsigned lane product.
#[inline(always)]
fn product_high_unsigned(left: Lanes, right: Lanes) -> Lanes {
    std::array::from_fn(|lane| ((u32::from(left[lane]) * u32::from(right[lane])) >> 16) as u16)
}

/// The high 16 bits of signed `left` times unsigned `right`. An unsigned
/// lane with its top bit set exceeds its signed reading by 2^16.
#[inline(always)]
fn product_high_signed_unsigned(left: Lanes, right: Lanes) -> Lanes {
    let high = product_high(left, right);
    let correction = negative(right);
    std::array::from_fn(|lane| high[lane].wrapping_add(left[lane] & correction[lane]))
}

/// Saturate each 32-bit lane value, given as high and low halves, to i16.
#[inline(always)]
fn clamp_signed(high: Lanes, low: Lanes) -> Lanes {
    let sign = negative(low);
    let fits: Lanes = std::array::from_fn(|lane| all(high[lane] == sign[lane]));
    let limit = negative(high).map(|lane| 0x7fff ^ lane);
    choose(fits, low, limit)
}

/// Add a 48-bit lane value to the accumulator slices, wrapping.
#[inline(always)]
fn add_accumulator(accumulator: [Lanes; 3], addend: [Lanes; 3]) -> [Lanes; 3] {
    let [high, middle, low] = accumulator;
    let [add_high, add_middle, add_low] = addend;
    let next_low: Lanes = std::array::from_fn(|lane| low[lane].wrapping_add(add_low[lane]));
    // Carries as masks: subtracting all ones adds one.
    let low_carry: Lanes = std::array::from_fn(|lane| all(next_low[lane] < low[lane]));
    let partial: Lanes = std::array::from_fn(|lane| middle[lane].wrapping_add(add_middle[lane]));
    let next_middle: Lanes =
        std::array::from_fn(|lane| partial[lane].wrapping_sub(low_carry[lane]));
    // At most one of the two middle additions carries.
    let middle_carry: Lanes = std::array::from_fn(|lane| {
        all(partial[lane] < middle[lane]) | all(next_middle[lane] < partial[lane])
    });
    let next_high = std::array::from_fn(|lane| {
        high[lane]
            .wrapping_add(add_high[lane])
            .wrapping_sub(middle_carry[lane])
    });
    [next_high, next_middle, next_low]
}

/// The vector registers and accumulator slices as the guest's bytes.
mod guest_bytes {
    use super::{Lanes, bytes_lanes, lane_bytes};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S: Serializer, const N: usize>(
        vectors: &[Lanes; N],
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        [[u8; 16]; N]: Serialize,
    {
        vectors
            .map(|lanes| lane_bytes(&lanes))
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        deserializer: D,
    ) -> Result<[Lanes; N], D::Error>
    where
        [[u8; 16]; N]: Deserialize<'de>,
    {
        Ok(<[[u8; 16]; N]>::deserialize(deserializer)?.map(|bytes| bytes_lanes(&bytes)))
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct VectorUnit {
    #[serde(with = "guest_bytes")]
    registers: [Lanes; 32],
    // High, middle, then low accumulator slices, each in vector lane order.
    #[serde(with = "guest_bytes")]
    accumulator: [Lanes; 3],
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

    fn register_bytes(&self, register: usize) -> [u8; 16] {
        lane_bytes(&self.registers[register])
    }

    pub(crate) fn read_scalar(&self, register: usize, byte: usize) -> u32 {
        let vector = self.register_bytes(register);
        i16::from_be_bytes([vector[byte], vector[(byte + 1) & 15]]) as i32 as u32
    }

    pub(crate) fn write_scalar(&mut self, register: usize, byte: usize, value: u32) {
        let mut vector = self.register_bytes(register);
        let [high, low] = (value as u16).to_be_bytes();
        vector[byte] = high;
        if byte < 15 {
            vector[byte + 1] = low;
        }
        self.registers[register] = bytes_lanes(&vector);
    }

    pub(crate) fn load_bytes(
        &mut self,
        memory: &SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
        width: usize,
    ) {
        // An even element and two bytes replace one complete lane. DMEM
        // still handles unaligned addresses and wrapping at the bank end.
        if width == 2 && first.is_multiple_of(2) {
            self.registers[register][first / 2] = u16::from_be_bytes(memory.read_dmem(address));
            return;
        }
        if width == 8 && first.is_multiple_of(8) {
            // Either half replaces four whole lanes without reading the other half.
            let bytes = memory.read_dmem::<8>(address);
            let halves = self.registers[register].as_chunks_mut::<4>().0;
            for (lane, &pair) in halves[first / 8].iter_mut().zip(bytes.as_chunks::<2>().0) {
                *lane = u16::from_be_bytes(pair);
            }
            return;
        }
        if first == 0 && width == 16 {
            self.registers[register] = bytes_lanes(&memory.read_dmem(address));
            return;
        }
        let count = width.min(16 - first);
        let mut vector = self.register_bytes(register);
        for (index, byte) in vector[first..first + count].iter_mut().enumerate() {
            *byte = memory.read_dmem::<1>(address.wrapping_add(index as u32))[0];
        }
        self.registers[register] = bytes_lanes(&vector);
    }

    pub(crate) fn store_bytes(
        &self,
        memory: &mut SpLocalMemory,
        register: usize,
        first: usize,
        address: u32,
        width: usize,
    ) {
        if width == 2 && first.is_multiple_of(2) {
            // Right stores can start past byte 15 and wrap in the register.
            let lane = self.registers[register][(first & 15) / 2];
            memory.write_dmem(address, &lane.to_be_bytes());
            return;
        }
        if width == 8 && first.is_multiple_of(8) {
            let half = self.registers[register].as_chunks::<4>().0[(first & 15) / 8];
            memory.write_dmem(address, half.map(u16::to_be_bytes).as_flattened());
            return;
        }
        // The source wraps every 16 bytes, even when a right store starts
        // past the last lane. Keep byte zero at the most significant end.
        let vector = u128::from_be_bytes(self.register_bytes(register));
        let bytes = vector.rotate_left(first as u32 * 8).to_be_bytes();
        memory.write_dmem(address, &bytes[..width]);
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
        self.registers[register] = std::array::from_fn(|lane| {
            let index = (offset.wrapping_add(lane * stride) & 15) as u32;
            let [value] = memory.read_dmem(start.wrapping_add(index));
            u16::from(value) << shift
        });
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
            let shift = 8 - usize::from(shift_by_seven ^ (selected >= 8));
            (vector[selected & 7] >> shift) as u8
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
        let vector = self.register_bytes(register);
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
        let mut vector = self.register_bytes(register);
        vector[element..end].copy_from_slice(&unpacked[element..end]);
        self.registers[register] = bytes_lanes(&vector);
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
                (vector[lane] >> 7) as u8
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
        // Lane n of each target takes window bytes 2n and 2n + 1.
        for (lane, byte) in (0..8).zip((0..16).step_by(2)) {
            let target = register_group + ((element / 2 + lane) & 7);
            self.registers[target][lane] = u16::from_be_bytes([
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
            let [high, low] =
                self.registers[register_group + index][(lane_offset / 2 + index) & 7].to_be_bytes();
            let destination = (address_offset + 2 * index) & 15;
            window[destination] = high;
            window[(destination + 1) & 15] = low;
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
        self.execute_function(word & 63, word)
    }

    /// Borrow the lane arrays, VCO, VCC and VCE. Keep divider state and
    /// the layout of the vector unit private to the core.
    #[cfg(feature = "native-rsp")]
    pub(crate) fn banks<'a>(
        &'a mut self,
        dmem: &'a mut [u8; 0x1000],
    ) -> pinch64_native::rsp::Banks<'a> {
        pinch64_native::rsp::Banks {
            dmem,
            vectors: &mut self.registers,
            accumulator: &mut self.accumulator,
            vco: &mut self.vco,
            vcc: &mut self.vcc,
            vce: &mut self.vce,
        }
    }

    /// Registers, accumulator, VCO, VCC, VCE and divider.
    #[cfg(feature = "flat-runtime")]
    #[allow(clippy::type_complexity)]
    pub(crate) fn flat_view(
        &mut self,
    ) -> (
        &mut [Lanes; 32],
        &mut [Lanes; 3],
        &mut u16,
        &mut u16,
        &mut u8,
        &mut Divider,
    ) {
        (
            &mut self.registers,
            &mut self.accumulator,
            &mut self.vco,
            &mut self.vcc,
            &mut self.vce,
            &mut self.divider,
        )
    }

    /// The function's own code for vector compute words: `execute`
    /// without the decode of the function field.
    #[cfg(feature = "native-rsp")]
    pub(crate) fn function(word: u32) -> fn(&mut Self, u32) -> bool {
        macro_rules! table {
            ($($function:literal)*) => {
                [$(Self::execute_function_of::<$function> as fn(&mut Self, u32) -> bool),*]
            };
        }
        let table = table!(
            0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
            32 33 34 35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63
        );
        table[(word & 63) as usize]
    }

    #[cfg(feature = "native-rsp")]
    fn execute_function_of<const FUNCTION: u32>(&mut self, word: u32) -> bool {
        self.execute_function(FUNCTION, word)
    }

    #[inline(always)]
    fn execute_function(&mut self, function: u32, word: u32) -> bool {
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
            0x04..=0x06 => self.multiply_partial::<false>(function, element, vs, vt),
            0x0c..=0x0e => self.multiply_partial::<true>(function, element, vs, vt),
            0x10 | 0x11 | 0x14 | 0x15 => self.add_sub(function, element, vs, vt),
            0x12 | 0x16..=0x1c | 0x1e | 0x1f | 0x2e | 0x2f | 0x38..=0x3e => {
                self.write_low_sum(element, vs, vt);
                [0; 8]
            }
            0x13 => self.apply_sign(element, vs, vt),
            0x1d => match element {
                8..=10 => self.accumulator[element - 8],
                _ => [0; 8],
            },
            0x20..=0x23 | 0x27 => self.select(function, element, vs, vt),
            0x24 => self.clip_low(element, vs, vt),
            0x25 | 0x26 => self.clip_signed(element, vs, vt, function == 0x25),
            0x28..=0x2d => {
                let a = self.registers[vs];
                let b = self.routed(vt, element);
                let and: Lanes = std::array::from_fn(|lane| a[lane] & b[lane]);
                let or: Lanes = std::array::from_fn(|lane| a[lane] | b[lane]);
                let xor: Lanes = std::array::from_fn(|lane| a[lane] ^ b[lane]);
                let result = match function {
                    0x28 => and,
                    0x29 => and.map(|lane| !lane),
                    0x2a => or,
                    0x2b => or.map(|lane| !lane),
                    0x2c => xor,
                    0x2d => xor.map(|lane| !lane),
                    _ => unreachable!("qualified vector boolean function"),
                };
                self.accumulator[2] = result;
                result
            }
            0x30..=0x36 => {
                let routed = self.routed(vt, element);
                let lane = vs & 7;
                let mut result = self.registers[vd];
                result[lane] = if function == 0x33 {
                    routed[lane]
                } else {
                    // The scalar operand uses the raw lane selector. ACC_LO uses routing.
                    let operand = self.registers[vt][element & 7];
                    self.divider.execute(function, operand)
                };
                self.accumulator[2] = routed;
                result
            }
            0x37 | 0x3f => return true,
            _ => return false,
        };
        self.registers[vd] = value;
        true
    }

    /// VT's lanes as the element field routes them to each lane.
    #[inline(always)]
    fn routed(&self, vt: usize, element: usize) -> Lanes {
        let source = &self.registers[vt];
        match element {
            0 | 1 => *source,
            8..=15 => [source[element & 7]; 8],
            2 | 3 => std::array::from_fn(|lane| source[(lane & !1) | (element & 1)]),
            _ => std::array::from_fn(|lane| source[(lane & !3) | (element & 3)]),
        }
    }

    fn write_low_sum(&mut self, element: usize, vs: usize, vt: usize) {
        let a = self.registers[vs];
        let b = self.routed(vt, element);
        self.accumulator[2] = std::array::from_fn(|lane| a[lane].wrapping_add(b[lane]));
    }

    fn multiply_fraction(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> Lanes {
        let left = self.registers[vs];
        let right = self.routed(vt, element);
        let (upper, lower) = (product_high(left, right), product_low(left, right));
        // The doubled product as 48-bit slices. Doubling (-32768)^2 sets bit
        // 31 of a positive value, so the top slice extends the undoubled sign.
        let doubled = [
            negative(upper),
            std::array::from_fn(|lane| upper[lane] << 1 | lower[lane] >> 15),
            lower.map(|lane| lane << 1),
        ];
        // VMULF/U round once. VMACF/U add to the accumulator instead.
        let base = if function & 8 != 0 {
            self.accumulator
        } else {
            [[0; 8], [0; 8], [0x8000; 8]]
        };
        self.accumulator = add_accumulator(base, doubled);
        let [high, middle, _] = self.accumulator;
        if function & 1 == 0 {
            return clamp_signed(high, middle);
        }
        // VMULU/VMACU clamp negative values to 0 and large ones to 0xffff.
        let small: Lanes =
            std::array::from_fn(|lane| all(high[lane] == 0 && middle[lane] < 0x8000));
        let large = choose(negative(high), [0; 8], [u16::MAX; 8]);
        choose(small, middle, large)
    }

    fn quantize(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> Lanes {
        let left = signed(&self.registers[vs]);
        let right = signed(&self.routed(vt, element));
        let mut result = [0; 8];
        for lane in 0..8 {
            let accumulator = if function == 0x03 {
                let product = i64::from(left[lane]) * i64::from(right[lane]);
                (product + 31 * i64::from(product < 0)) << 16
            } else {
                let prior = Self::read_accumulator_lane(&self.accumulator, lane);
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
            Self::write_accumulator_lane(&mut self.accumulator, lane, accumulator);
            let output = (accumulator >> 17).clamp(i64::from(i16::MIN), i64::from(i16::MAX));
            result[lane] = output as u16 & 0xfff0;
        }
        result
    }

    fn multiply_partial<const ACCUMULATE: bool>(
        &mut self,
        function: u32,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> Lanes {
        let left = self.registers[vs];
        let right = self.routed(vt, element);
        // Each partial product enters the 48-bit accumulator at bit 0.
        let product = match function & 7 {
            // VMUDL/VMADL: the upper half of an unsigned product.
            0x04 => [[0; 8], [0; 8], product_high_unsigned(left, right)],
            // VMUDM/VMADM: signed VS times unsigned VT.
            0x05 => {
                let middle = product_high_signed_unsigned(left, right);
                [negative(middle), middle, product_low(left, right)]
            }
            // VMUDN/VMADN: unsigned VS times signed VT.
            0x06 => {
                let middle = product_high_signed_unsigned(right, left);
                [negative(middle), middle, product_low(left, right)]
            }
            _ => unreachable!("qualified vector partial product"),
        };
        if !ACCUMULATE {
            // No saturation can change these slices.
            self.accumulator = product;
            return product[if function & 7 == 0x05 { 1 } else { 2 }];
        }
        self.accumulator = add_accumulator(self.accumulator, product);
        let [high, middle, low] = self.accumulator;
        if function & 7 == 0x05 {
            return clamp_signed(high, middle);
        }
        // The low slice is valid when the high slice sign extends the middle.
        let sign = negative(middle);
        let fits: Lanes = std::array::from_fn(|lane| all(high[lane] == sign[lane]));
        choose(fits, low, choose(negative(high), [0; 8], [u16::MAX; 8]))
    }

    fn multiply_high<const ACCUMULATE: bool>(
        &mut self,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> Lanes {
        let left = self.registers[vs];
        let right = self.routed(vt, element);
        // The product starts at bit 16, so it cannot change ACC_LO.
        let (upper, lower) = (product_high(left, right), product_low(left, right));
        let [high, middle] = if ACCUMULATE {
            let [high, middle, low] = self.accumulator;
            let [high, middle, _] = add_accumulator([high, middle, [0; 8]], [upper, lower, [0; 8]]);
            self.accumulator = [high, middle, low];
            [high, middle]
        } else {
            self.accumulator = [upper, lower, [0; 8]];
            [upper, lower]
        };
        clamp_signed(high, middle)
    }

    fn round_accumulator(
        &mut self,
        toward_negative: bool,
        element: usize,
        vs: usize,
        vt: usize,
    ) -> Lanes {
        let source = signed(&self.routed(vt, element));
        // The encoded VS field selects a shift without reading a register.
        let shift = (vs & 1) * 16;
        let mut result = [0; 8];
        for lane in 0..8 {
            let prior = Self::read_accumulator_lane(&self.accumulator, lane);
            let accumulator = if (prior < 0) == toward_negative {
                Self::wrap_accumulator(prior + (i64::from(source[lane]) << shift))
            } else {
                prior
            };
            Self::write_accumulator_lane(&mut self.accumulator, lane, accumulator);
            result[lane] =
                (accumulator >> 16).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as u16;
        }
        result
    }

    fn wrap_accumulator(value: i64) -> i64 {
        // Discard bits above bit 47 and sign-extend the stored value.
        (value << 16) >> 16
    }

    fn read_accumulator_lane(accumulator: &[Lanes; 3], lane: usize) -> i64 {
        let [high, middle, low] = accumulator;
        (i64::from(high[lane] as i16) << 32)
            | (i64::from(middle[lane]) << 16)
            | i64::from(low[lane])
    }

    fn write_accumulator_lane(accumulator: &mut [Lanes; 3], lane: usize, value: i64) {
        accumulator[0][lane] = (value >> 32) as u16;
        accumulator[1][lane] = (value >> 16) as u16;
        accumulator[2][lane] = value as u16;
    }

    fn add_sub(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> Lanes {
        let left = self.registers[vs];
        let right = self.routed(vt, element);
        let (raw, result, outgoing) = match function {
            0x14 => {
                // VADDC
                let sum: Lanes = std::array::from_fn(|lane| left[lane].wrapping_add(right[lane]));
                let carry = flag_bits(std::array::from_fn(|lane| all(sum[lane] < left[lane])));
                (sum, sum, carry)
            }
            0x15 => {
                // VSUBC
                let difference: Lanes =
                    std::array::from_fn(|lane| left[lane].wrapping_sub(right[lane]));
                let borrow = flag_bits(std::array::from_fn(|lane| all(left[lane] < right[lane])));
                let nonzero = flag_bits(difference.map(|lane| all(lane != 0)));
                (difference, difference, borrow | nonzero << 8)
            }
            0x10 | 0x11 => {
                // VADD and VSUB consume VCO's low carry bits.
                let incoming = self.vco;
                let wide: [i32; 8] = std::array::from_fn(|lane| {
                    let a = i32::from(left[lane] as i16);
                    let b = i32::from(right[lane] as i16);
                    let carry_or_borrow = i32::from((incoming >> lane) & 1);
                    if function == 0x10 {
                        a + b + carry_or_borrow
                    } else {
                        a - b - carry_or_borrow
                    }
                });
                (wide.map(|lane| lane as u16), wide.map(saturate), 0)
            }
            _ => unreachable!("qualified vector add or subtract function"),
        };
        self.vco = outgoing;
        self.accumulator[2] = raw;
        result
    }

    fn apply_sign(&mut self, element: usize, vs: usize, vt: usize) -> Lanes {
        let signs = self.registers[vs];
        let values = self.routed(vt, element);
        let negated: Lanes = values.map(u16::wrapping_neg);
        let zero = signs.map(|lane| all(lane == 0));
        let minus = negative(signs);
        let raw = choose(zero, [0; 8], choose(minus, negated, values));
        self.accumulator[2] = raw;
        // Only negating -32768 leaves i16.
        let overflow: Lanes = std::array::from_fn(|lane| all(raw[lane] == 0x8000) & minus[lane]);
        choose(overflow, [0x7fff; 8], raw)
    }

    fn select(&mut self, function: u32, element: usize, vs: usize, vt: usize) -> Lanes {
        let left = self.registers[vs];
        let right = self.routed(vt, element);
        let (high, low) = (flag_masks(self.vco >> 8), flag_masks(self.vco));
        let less: Lanes =
            std::array::from_fn(|lane| all((left[lane] as i16) < (right[lane] as i16)));
        let equal: Lanes = std::array::from_fn(|lane| all(left[lane] == right[lane]));
        let both: Lanes = std::array::from_fn(|lane| high[lane] & low[lane]);
        let take_left: Lanes = match function {
            // VLT
            0x20 => std::array::from_fn(|lane| less[lane] | equal[lane] & both[lane]),
            // VEQ
            0x21 => std::array::from_fn(|lane| equal[lane] & !high[lane]),
            // VNE
            0x22 => std::array::from_fn(|lane| !equal[lane] | high[lane]),
            // VGE
            0x23 => std::array::from_fn(|lane| !less[lane] & !(equal[lane] & both[lane])),
            // VMRG
            0x27 => flag_masks(self.vcc),
            _ => unreachable!("qualified vector comparison or merge"),
        };
        let result = choose(take_left, left, right);
        if function != 0x27 {
            self.vcc = flag_bits(take_left);
        }
        self.vco = 0;
        self.accumulator[2] = result;
        result
    }

    fn clip_low(&mut self, element: usize, vs: usize, vt: usize) -> Lanes {
        let a = self.registers[vs];
        let b = self.routed(vt, element);
        let opposite = flag_masks(self.vco);
        let keep = flag_masks(self.vco >> 8);
        let old_low = flag_masks(self.vcc);
        let old_high = flag_masks(self.vcc >> 8);
        let extended = flag_masks(u16::from(self.vce));
        // An opposite-sign lane can update only the low VCC bit.
        // With VCE, accept unsigned sums through 65536 inclusive.
        // Without it, only an exact zero qualifies. High VCO locks
        // both bits, regardless of the two operands.
        let low = std::array::from_fn(|i| {
            let (sum, carry) = a[i].overflowing_add(b[i]);
            let zero = all(sum == 0);
            let fits = all(!carry);
            let accept = (zero & fits) | ((zero | fits) & extended[i]);
            let update = opposite[i] & !keep[i];
            (old_low[i] & !update) | (accept & update)
        });
        let high = std::array::from_fn(|i| {
            let retain = opposite[i] | keep[i];
            (old_high[i] & retain) | (all(a[i] >= b[i]) & !retain)
        });
        self.vcc = flag_bits(low) | flag_bits(high) << 8;
        self.vco = 0;
        self.vce = 0;
        let limit = choose(opposite, b.map(u16::wrapping_neg), b);
        let result = choose(choose(opposite, low, high), limit, a);
        self.accumulator[2] = result;
        result
    }

    fn clip_signed(
        &mut self,
        element: usize,
        vs: usize,
        vt: usize,
        twos_complement: bool,
    ) -> Lanes {
        let a = self.registers[vs];
        let b = self.routed(vt, element);
        let opposite = negative(std::array::from_fn(|i| a[i] ^ b[i]));
        // With equal signs, compare a - b. Otherwise the signed delta is
        // a + b for VCH or a + b + 1 for VCR. Each fits in i16, even
        // when forming the limit itself wraps (negating -32768).
        let limit = std::array::from_fn(|i| {
            let value = b[i] ^ opposite[i];
            if twos_complement {
                value.wrapping_sub(opposite[i])
            } else {
                value
            }
        });
        let delta: Lanes = std::array::from_fn(|i| a[i].wrapping_sub(limit[i]));
        let low = choose(opposite, delta.map(|d| all(d as i16 <= 0)), negative(b));
        let high = choose(opposite, negative(b), delta.map(|d| all(d as i16 >= 0)));
        self.vcc = flag_bits(low) | flag_bits(high) << 8;
        if twos_complement {
            // An opposite-sign sum of -1 acts like equality for VCO.
            let extension = std::array::from_fn(|i| all(delta[i] == u16::MAX) & opposite[i]);
            let different = std::array::from_fn(|i| all(delta[i] != 0) & !extension[i]);
            self.vce = flag_bits(extension) as u8;
            self.vco = flag_bits(opposite) | flag_bits(different) << 8;
        } else {
            self.vco = 0;
            self.vce = 0;
        }
        let result = choose(choose(opposite, low, high), limit, a);
        self.accumulator[2] = result;
        result
    }

    pub(crate) fn hash_state(&self, hash: &mut Sha256) {
        for vector in self.registers.iter().chain(&self.accumulator) {
            hash.update(lane_bytes(vector));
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
    use sha2::{Digest, Sha256};

    #[test]
    fn lanes_keep_guest_byte_order_in_scalar_moves_snapshots_and_hashes() {
        let mut vector = VectorUnit::default();
        vector.registers[0] = [
            0x0102, 0x0304, 0x0506, 0x0708, 0x090a, 0x0b0c, 0x0d0e, 0x0f10,
        ];
        vector.accumulator[1] = [0x1112, 0, 0, 0, 0, 0, 0, 0];
        // Lane 0 holds guest bytes 0 (high) and 1; byte 1 starts mid-lane.
        assert_eq!(vector.read_scalar(0, 1), 0x0203);
        assert_eq!(vector.read_scalar(0, 15), 0x1001);
        // MTC2 at byte 15 writes only the high byte, into lane 7's low byte.
        vector.write_scalar(1, 15, 0xaabb);
        assert_eq!(vector.registers[1], [0, 0, 0, 0, 0, 0, 0, 0x00aa]);
        vector.registers[1] = [0; 8];
        let guest: Vec<u8> = (1..=16).collect();
        let encoded = postcard::to_allocvec(&vector).unwrap();
        assert_eq!(&encoded[..16], guest.as_slice());
        // Then 31 zero registers, the zero high slice and the middle slice.
        assert_eq!(&encoded[16 * 33..16 * 33 + 2], &[0x11, 0x12]);
        let decoded: VectorUnit = postcard::from_bytes(&encoded).unwrap();
        assert_eq!(decoded.registers, vector.registers);
        assert_eq!(decoded.accumulator, vector.accumulator);
        let mut hash = Sha256::default();
        vector.hash_state(&mut hash);
        let mut expected = Sha256::default();
        expected.update(&guest);
        expected.update([0; 16 * 32]);
        expected.update([0x11, 0x12]);
        expected.update([0; 14 + 16]);
        expected.update([0; 5]);
        vector.divider.hash_state(&mut expected);
        assert_eq!(hash.finalize(), expected.finalize());
    }

    #[test]
    fn high_product_accumulates_without_replacing_the_low_slice() {
        let mut vector = VectorUnit::default();
        vector.registers[1] = [0xffff; 8];
        vector.registers[2] = [0xffff; 8];
        // VMUDL seeds 0xfffe from the unsigned product 0xffff * 0xffff.
        assert!(vector.execute(0x4a02_0804));
        // VMADH accumulates (-1 * -1) into the upper slices.
        assert!(vector.execute(0x4a02_080f));
        assert_eq!(vector.accumulator[0], [0; 8]);
        assert_eq!(vector.accumulator[1], [1; 8]);
        assert_eq!(vector.accumulator[2], [0xfffe; 8]);
        assert_eq!(vector.registers[0], [1; 8]);
        // VMUDH seeds the same upper slices and clears the previous low slice.
        assert!(vector.execute(0x4a02_0807));
        assert_eq!(vector.accumulator[2], [0; 8]);
        assert_eq!(vector.registers[0], [1; 8]);
    }

    #[test]
    fn high_product_direct_and_broadcast_wrap_saturate_and_preserve_low() {
        let mut initial = VectorUnit::default();
        initial.registers[1] = [1, 0xfffd, 0x7fff, 0x8000, 4, 0xfffe, 0x7fff, 0x8000];
        initial.registers[2] = [0xfffe, 7, 0x7fff, 0x8000, 0xfffb, 123, 0xff80, 127];
        initial.accumulator[0] = [0, 0, 0x7fff, 0x7fff, 0x8000, 0x8000, 0xffff, 0];
        initial.accumulator[1] = [0, 3, 0xffff, 0, 0, 2, 0xffff, 0];
        initial.accumulator[2] = [0xabcd; 8];

        // VMADH rotates through the upper 32 bits of its 48-bit accumulator.
        // VD aliases VS in direct mode and VT in broadcast mode.
        let mut direct = initial.clone();
        assert!(direct.execute(0x4a02_084f)); // VMADH v1, v1, v2[0]
        assert_eq!(
            direct.accumulator,
            [
                [
                    0xffff, 0xffff, 0xbfff, 0xbfff, 0x7fff, 0x7fff, 0xffc0, 0xffc0
                ],
                [0xfffe, 0xffee, 0, 0, 0xffec, 0xff0c, 0x007f, 0x8000],
                initial.accumulator[2],
            ]
        );
        assert_eq!(
            direct.registers[1],
            [
                0xfffe, 0xffee, 0x8000, 0x8000, 0x7fff, 0x7fff, 0x8000, 0x8000
            ],
        );

        let mut broadcast = initial.clone();
        assert!(broadcast.execute(0x4bc2_088f)); // VMADH v2, v1, v2[14]
        assert_eq!(
            broadcast.accumulator,
            [
                [0xffff, 0, 0x7fc0, 0x803f, 0x7fff, 0x8000, 0xffc0, 0x0040],
                [0xff80, 0x0183, 0x007f, 0, 0xfe00, 0x0102, 0x007f, 0],
                initial.accumulator[2],
            ]
        );
        assert_eq!(
            broadcast.registers[2],
            [
                0xff80, 0x0183, 0x7fff, 0x8000, 0x7fff, 0x8000, 0x8000, 0x7fff
            ],
        );
    }
}
