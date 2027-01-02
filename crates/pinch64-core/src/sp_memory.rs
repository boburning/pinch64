// SPDX-License-Identifier: GPL-3.0-or-later

use crate::PhysicalAddress;

pub(crate) const BANK_BYTES: usize = 0x1000;

/// The two SP local-memory banks in guest byte order, with DMEM first.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SpLocalMemory {
    #[serde(skip)]
    pub(crate) camera: Option<Box<crate::rsp::camera::Camera>>,
    /// Host observation, which a copy shares.
    #[cfg(feature = "graphics-tasks")]
    #[serde(skip)]
    pub(crate) tasks: crate::graphics_tasks::Tap,
    #[serde(with = "crate::snapshot::bytes")]
    banks: Box<[u8; 2 * BANK_BYTES]>,
    /// Host bookkeeping for compiled RSP blocks; not guest state.
    #[cfg(feature = "native-rsp")]
    #[serde(skip, default = "ImemGeneration::fresh")]
    imem: ImemGeneration,
}

/// Names one IMEM content. Every IMEM change takes a value no memory has
/// held, so an equal generation means equal IMEM, also across clones.
#[cfg(feature = "native-rsp")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ImemGeneration(u64);

#[cfg(feature = "native-rsp")]
impl ImemGeneration {
    fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Clone for SpLocalMemory {
    fn clone(&self) -> Self {
        Self {
            camera: self.camera.clone(),
            #[cfg(feature = "graphics-tasks")]
            tasks: self.tasks.clone(),
            banks: self.banks.clone(),
            #[cfg(feature = "native-rsp")]
            imem: self.imem,
        }
    }

    // Copy into the existing banks instead of allocating new ones.
    fn clone_from(&mut self, source: &Self) {
        self.camera.clone_from(&source.camera);
        #[cfg(feature = "graphics-tasks")]
        self.tasks.clone_from(&source.tasks);
        // Local RSP clocks can change DMEM while the same IMEM is
        // reused across many consecutive lead checkpoints.
        #[cfg(feature = "native-rsp")]
        if self.imem == source.imem {
            self.banks[..BANK_BYTES].copy_from_slice(&source.banks[..BANK_BYTES]);
            return;
        }
        self.banks.copy_from_slice(source.banks.as_slice());
        #[cfg(feature = "native-rsp")]
        {
            self.imem = source.imem;
        }
    }
}

impl Default for SpLocalMemory {
    fn default() -> Self {
        Self {
            camera: None,
            #[cfg(feature = "graphics-tasks")]
            tasks: Default::default(),
            banks: Box::new([0; 2 * BANK_BYTES]),
            #[cfg(feature = "native-rsp")]
            imem: ImemGeneration::fresh(),
        }
    }
}

impl SpLocalMemory {
    // N64brew Memory map rev. 5763: bits 13–17 mirror both banks
    // within the CPU aperture. Bit 12 selects DMEM or IMEM.
    pub(crate) fn in_cpu_aperture(physical: PhysicalAddress) -> bool {
        (0x0400_0000..=0x0403_ffff).contains(&physical.0)
    }

    fn offset(physical: PhysicalAddress) -> Option<usize> {
        let address = physical.0;
        if !Self::in_cpu_aperture(physical) || !address.is_multiple_of(4) {
            return None;
        }
        Some((address as usize) & (2 * BANK_BYTES - 1))
    }

    pub(crate) fn read_word(&self, address: PhysicalAddress) -> Option<u32> {
        let offset = Self::offset(address)?;
        let bytes = self.banks[offset..offset + 4]
            .try_into()
            .expect("aligned SP word");
        Some(u32::from_be_bytes(bytes))
    }

    pub(crate) fn write_word(&mut self, address: PhysicalAddress, word: u32) -> bool {
        let Some(offset) = Self::offset(address) else {
            return false;
        };
        self.touch(offset);
        if let Some(camera) = &mut self.camera {
            camera.overwritten(offset);
        }
        self.banks[offset..offset + 4].copy_from_slice(&word.to_be_bytes());
        true
    }

    pub(crate) fn instruction(&self, pc: u16) -> u32 {
        let offset = BANK_BYTES + usize::from(pc);
        let bytes = self.banks[offset..offset + 4]
            .try_into()
            .expect("aligned RSP PC");
        u32::from_be_bytes(bytes)
    }

    // RSP scalar and vector accesses wrap each byte within DMEM. For
    // wide copies, check that the entire slice fits before IMEM.
    // CPU accesses use the separately decoded aperture above.
    pub(crate) fn read_dmem<const WIDTH: usize>(&self, address: u32) -> [u8; WIDTH] {
        let start = address as usize & (BANK_BYTES - 1);
        if WIDTH >= 8
            && let Some(bytes) = self.banks[start..BANK_BYTES].first_chunk()
        {
            return *bytes;
        }
        std::array::from_fn(|offset| self.banks[(start + offset) & (BANK_BYTES - 1)])
    }

    pub(crate) fn write_dmem(&mut self, address: u32, bytes: &[u8]) {
        let start = address as usize & (BANK_BYTES - 1);
        if bytes.len() >= 8
            && let Some(out) = self.banks[start..BANK_BYTES].get_mut(..bytes.len())
        {
            out.copy_from_slice(bytes);
            return;
        }
        for (offset, byte) in bytes.iter().enumerate() {
            self.banks[(start + offset) & (BANK_BYTES - 1)] = *byte;
        }
    }

    /// The DMEM bank, for compiled RSP blocks and what observes a task.
    #[cfg(any(feature = "native-rsp", feature = "graphics-tasks"))]
    pub(crate) fn dmem_mut(&mut self) -> &mut [u8; BANK_BYTES] {
        (&mut self.banks[..BANK_BYTES])
            .try_into()
            .expect("DMEM bank")
    }

    #[cfg(feature = "native-rsp")]
    pub(crate) fn imem(&self) -> &[u8; BANK_BYTES] {
        (&self.banks[BANK_BYTES..]).try_into().expect("IMEM bank")
    }

    /// One or more consecutive eight-byte beats within one bank.
    pub(crate) fn dma_bytes(&mut self, address: u16, bytes: usize) -> &mut [u8] {
        let offset = usize::from(address);
        debug_assert!(offset.is_multiple_of(8) && bytes.is_multiple_of(8));
        debug_assert!(offset % BANK_BYTES + bytes <= BANK_BYTES);
        self.touch(offset);
        &mut self.banks[offset..offset + bytes]
    }

    /// The current IMEM content's generation.
    #[cfg(feature = "native-rsp")]
    pub(crate) fn imem_generation(&self) -> ImemGeneration {
        self.imem
    }

    /// Record a possible change at this bank offset. Callers' accesses stay
    /// aligned within one bank, so the start offset names the bank.
    fn touch(&mut self, offset: usize) {
        #[cfg(feature = "native-rsp")]
        if offset >= BANK_BYTES {
            self.imem = ImemGeneration::fresh();
        }
        #[cfg(not(feature = "native-rsp"))]
        let _ = offset;
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.banks.as_slice()
    }
}

#[cfg(all(test, feature = "native-rsp"))]
mod tests {
    use super::SpLocalMemory;
    use crate::PhysicalAddress;

    #[test]
    fn imem_generation_changes_with_imem_and_follows_copies() {
        let mut memory = SpLocalMemory::default();
        let start = memory.imem_generation();
        assert!(memory.write_word(PhysicalAddress(0x0400_0ffc), 1));
        memory.write_dmem(0, &[1]);
        memory.dma_bytes(0x0ff8, 8).fill(2);
        assert_eq!(memory.imem_generation(), start, "DMEM only");

        assert!(memory.write_word(PhysicalAddress(0x0400_1000), 1));
        let written = memory.imem_generation();
        assert_ne!(written, start);
        memory.dma_bytes(0x1ff8, 8).fill(2);
        let beat = memory.imem_generation();
        assert_ne!(beat, written);

        let copy = memory.clone();
        assert_eq!(copy.imem_generation(), beat);
        let mut other = SpLocalMemory::default();
        assert_ne!(other.imem_generation(), beat, "fresh memory");
        other.clone_from(&memory);
        assert_eq!(other.imem_generation(), beat);
        assert_eq!(other.bytes(), memory.bytes());
        other.write_dmem(0xfff, &[3, 4]);
        assert_ne!(other.bytes(), memory.bytes());
        other.clone_from(&memory);
        assert_eq!(other.bytes(), memory.bytes());
        assert!(other.write_word(PhysicalAddress(0x0400_1000), 3));
        assert_ne!(other.imem_generation(), memory.imem_generation());

        let bytes = postcard::to_allocvec(&memory).expect("serializes");
        assert_eq!(bytes, postcard::to_allocvec(memory.bytes()).expect("bytes"));
        let restored: SpLocalMemory = postcard::from_bytes(&bytes).expect("restores");
        assert_eq!(restored.bytes(), memory.bytes());
        assert_ne!(restored.imem_generation(), beat, "restores take a new one");
    }
}
