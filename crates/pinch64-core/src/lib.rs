// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared guest machine library. Host configuration and I/O belong to adapters.

#![forbid(unsafe_code)]

/// Build version of the shared core.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

mod ai_activity;
pub use ai_activity::AiActivity;
mod boot;
mod cartridge;
mod code_record;
mod code_replay;
pub use code_record::{CartridgeLoad, CartridgeRead, CodeLine, CodeRecord, LineChange, READ_GAP};
pub use code_replay::{CodeReplay, ReplayedLine};
mod cop0;
mod cop1;
mod cpu_stall;
mod dcache;
mod diagnostic;
mod disk_drive;
mod disk_image;
mod dp;
mod execution;
mod flash;
#[cfg(feature = "graphics-tasks")]
mod graphics_tasks;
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
mod retire_record;
pub use retire_record::RetireRecord;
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
mod wider_view;

pub use boot::{CartridgeCic, DiskDriveCic, Ipl3BootError};
pub use cartridge::{
    BootTelevision, CARTRIDGE_ROM_MAX_BYTES, CARTRIDGE_ROM_MIN_BYTES, CartridgeHeader,
    CartridgeImage, CartridgeImageError, ConsoleChoices, EepromMode, SaveBoard, SaveChip,
    SaveDevice, SaveSource, Television, TvChoice,
};
pub use diagnostic::{EepromActivity, Snapshot, TestLoadError, TestWrite, TestWriteError};
#[cfg(feature = "rdp-output-window")]
pub use dp::RdpDrawRegisters;
pub use dp::{
    HIDDEN_RDRAM_POWER_ON, RDP_TMEM_BYTES, RdpCapture, RdpCommand, RdpCommands, RdpCompletion,
    RdpCompletionError, RdpHiddenWrite, RdpOutput, RdpStateRecord, RdpWrite,
};
pub use execution::{
    Access, ExecutionExit, IntegerIrReport, RunReport, RunRequest, SoftwareException, TlbFault,
};
pub use flash::Model as FlashModel;
#[cfg(feature = "graphics-tasks")]
pub use graphics_tasks::{
    GraphicsTask, GraphicsTaskEvent, GraphicsTaskRun, GraphicsTaskRunner, LoadedRow, RdramBytes,
};
pub use is_viewer::{IsViewerAttachError, IsViewerOutput};
pub use m1::{
    Accessory, AudioBatch, CONTROLLER_PAK_BYTES, CartridgeClock, ControllerPolls, ControllerState,
    GUEST_TICKS_PER_SECOND, GameBoyCartridge, GameBoyCartridgeError, GameBoyClock, GameBoyMapper,
    MOUSE_BUTTONS, MouseInput, PakChange, PakChangeError, SnapStationStatus, SnapshotError,
    Utterance, VideoError, VideoFrame, VoiceOutcomes,
};
pub use machine::{
    CpuObservation, DebugRegisters, DelaySlot, ExceptionRegisters, GuestTime, HostAccessError,
    Machine, PhysicalAddress, VirtualAddress,
};
pub use rdp_footprint::rdp_texture_load_span;
#[cfg(feature = "rdp-output-window")]
pub use reference::RdpDrawProgress;
#[cfg(feature = "compiled-cpu")]
pub use reference::fast::compiled::{CpuCompilation, CpuCompilationStats};
pub use reference::fast::{Engine, TimingProfile};
pub use snapshot::{SnapshotBuild, schema as snapshot_schema};

pub use disk_drive::{DiskDriveIpl, DiskDriveIplError, IPL_BYTES as DISK_DRIVE_IPL_BYTES};
pub use disk_image::{
    DISK_DUMP_MAX_BYTES, DISK_IMAGE_BYTES, DiskImage, DiskImageError, DiskRegion, DiskWrites,
    DiskWritesError, MAME_DISK_IMAGE_BYTES,
};
pub use ri::ExpansionPakError;
#[cfg(feature = "native-rsp")]
pub use rsp::{RspBlockStats, RspCompilationStats, RspIssueStats, RspPrepared};
pub use rsp::{RspExit, RspRunReport};
pub use sc64::{
    Sc64AttachError, Sc64UsbOutput, Sc64UsbPacket, SdCardImage, SdCardImageError, SdCardWrites,
    SdCardWritesError,
};
