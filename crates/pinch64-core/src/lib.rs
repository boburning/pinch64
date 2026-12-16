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
mod reference;
mod ri;
mod rsp;
mod rsp_divider;
mod rsp_pipeline;
mod rsp_vector;
mod save_boards;
mod sp_dma;
mod sp_memory;
mod tlb;
mod vi;

pub use boot::{CartridgeCic, Ipl3BootError};
pub use cartridge::{
    CARTRIDGE_ROM_MAX_BYTES, CartridgeHeader, CartridgeImage, CartridgeImageError,
};
pub use diagnostic::{Snapshot, TestLoadError, TestWrite, TestWriteError};
pub use dp::{
    HIDDEN_RDRAM_POWER_ON, RDP_TMEM_BYTES, RdpCapture, RdpCommand, RdpCompletion,
    RdpCompletionError, RdpHiddenWrite, RdpOutput, RdpStateRecord, RdpWrite,
};
#[cfg(feature = "rdp-publication-probe")]
pub use dp::{RdpDrawSourceObservation, RdpLoadTileSourceObservation};
pub use execution::{
    Access, ExecutionExit, IntegerIrReport, RunReport, RunRequest, SoftwareException, TlbFault,
};
pub use is_viewer::{IsViewerAttachError, IsViewerOutput};
pub use m1::{
    Accessory, AudioBatch, CONTROLLER_PAK_BYTES, ControllerState, GUEST_TICKS_PER_SECOND,
    GameBoyCartridge, GameBoyCartridgeError, GameBoyClock, GameBoyMapper, SnapshotError,
    VideoError, VideoFrame,
};
#[cfg(feature = "rdp-publication-probe")]
pub use reference::{
    RdpPublicationCpuStop, RdpPublicationMode, RdpPublicationProbe, RdpPublicationProgress,
    RdpPublicationRspStop,
};
#[cfg(feature = "rdp-publication-probe")]
pub use sp_dma::SpDmaDrawOverlap;

pub use machine::{CpuObservation, DelaySlot, GuestTime, Machine, PhysicalAddress, VirtualAddress};

pub use ri::ExpansionPakError;
pub use rsp::{RspExit, RspRunReport};

#[cfg(feature = "native-cpu")]
pub use reference::native::{NativeCpu, NativeCpuStats};
