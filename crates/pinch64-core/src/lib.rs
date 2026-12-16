// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared guest machine library. Host configuration and I/O belong to adapters.

#![forbid(unsafe_code)]

/// Build version of the shared core.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

mod boot;
mod cartridge;
mod cop0;
mod cop1;
mod cpu_stall;
mod dcache;
mod diagnostic;
mod dp;
mod execution;
mod flash;
mod hidden_rdram;
mod icache;
mod integer_ir;
mod ipl2_checksum;
mod is_viewer;
mod m1;
mod machine;
mod mi;
mod pi;
mod rdp_footprint;
mod reference;
mod ri;
mod rsp;
mod rsp_divider;
mod rsp_pipeline;
mod rsp_vector;
mod save_boards;
mod sc64;
mod snapshot;
mod sp_dma;
mod sp_memory;
mod tlb;
mod vi;

pub use boot::{CartridgeCic, Ipl3BootError};
pub use cartridge::{
    CARTRIDGE_ROM_MAX_BYTES, CARTRIDGE_ROM_MIN_BYTES, CartridgeHeader, CartridgeImage,
    CartridgeImageError, SaveBoard, SaveDevice, SaveSource,
};
pub use diagnostic::{EepromActivity, Snapshot, TestLoadError, TestWrite, TestWriteError};
#[cfg(feature = "rdp-output-window")]
pub use dp::RdpDrawRegisters;
pub use dp::{
    HIDDEN_RDRAM_POWER_ON, RDP_TMEM_BYTES, RdpCapture, RdpCommand, RdpCompletion,
    RdpCompletionError, RdpHiddenWrite, RdpOutput, RdpStateRecord, RdpWrite,
};
pub use execution::{
    Access, ExecutionExit, IntegerIrReport, RunReport, RunRequest, SoftwareException, TlbFault,
};
pub use is_viewer::{IsViewerAttachError, IsViewerOutput};
pub use m1::{
    Accessory, AudioBatch, CONTROLLER_PAK_BYTES, CartridgeClock, ControllerState,
    GUEST_TICKS_PER_SECOND, GameBoyCartridge, GameBoyCartridgeError, GameBoyClock, GameBoyMapper,
    PakChange, PakChangeError, SnapshotError, VideoError, VideoFrame,
};
pub use machine::{
    CpuObservation, DelaySlot, ExceptionRegisters, GuestTime, Machine, PhysicalAddress,
    VirtualAddress,
};
#[cfg(feature = "rdp-output-window")]
pub use reference::RdpDrawProgress;

pub use ri::ExpansionPakError;
pub use rsp::{RspExit, RspRunReport};
pub use sc64::{Sc64AttachError, SdCardImage, SdCardImageError};

#[cfg(feature = "native-cpu")]
pub use reference::native::{NativeCpu, NativeCpuStats};

/// PRIVATE audio diagnostics (never pushed).
pub(crate) mod audiag {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    pub(crate) static SEQ: AtomicU32 = AtomicU32::new(0);
    pub(crate) static TYPE: AtomicU32 = AtomicU32::new(u32::MAX);
    pub(crate) static AI_ADDR: AtomicU32 = AtomicU32::new(0);
    pub(crate) static DMA_DRAM: AtomicU32 = AtomicU32::new(0);
    pub(crate) static DMA_LEN: AtomicU32 = AtomicU32::new(0);
    pub(crate) static DMA_NZ: AtomicU64 = AtomicU64::new(0);
    pub(crate) static DMA_BYTES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static TASK_WBYTES: AtomicU64 = AtomicU64::new(0);
    pub(crate) static TASK_WNZ: AtomicU64 = AtomicU64::new(0);
    pub(crate) static TASK_WLO: AtomicU32 = AtomicU32::new(u32::MAX);
    pub(crate) static TASK_WHI: AtomicU32 = AtomicU32::new(0);
    pub(crate) fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
    }
    pub(crate) fn hex8(bytes: &[u8]) -> String {
        bytes.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }
    pub(crate) fn be(bytes: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
    }
    pub(crate) fn reset_task() {
        TASK_WBYTES.store(0, Relaxed);
        TASK_WNZ.store(0, Relaxed);
        TASK_WLO.store(u32::MAX, Relaxed);
        TASK_WHI.store(0, Relaxed);
    }
}
