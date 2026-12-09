//! Nominal VR4300 memory stall time for cold cartridge execution.
//!
//! Each cost is the PClocks an access holds the pipeline beyond the
//! instruction's own tick. The values follow the pinned CEN64 VR4300
//! pipeline model; see the architecture guide's CPU clock section for their
//! provenance and status.

/// One uncached word or doubleword access, fetch, load or store, at any
/// physical address (CEN64 `MEMORY_WORD_DELAY`).
pub(crate) const UNCACHED_ACCESS: u32 = 38;
/// One instruction-cache line fill on a fetch miss (CEN64
/// `ICACHE_ACCESS_DELAY`, 50 - 2).
pub(crate) const INSTRUCTION_LINE_FILL: u32 = 48;
/// One data-cache line fill on a load or store miss (CEN64
/// `DCACHE_ACCESS_DELAY`, 46 - 2).
pub(crate) const DATA_LINE_FILL: u32 = 44;
/// Writing back the dirty line that a data-cache fill replaces. CEN64 writes
/// the victim inside the same fill interlock; it is charged separately here.
pub(crate) const DATA_LINE_WRITE_BACK: u32 = 44;

/// The stall model's state: the ticks still owed by the last retired
/// instruction. No instruction issues and no interrupt is taken until they
/// elapse; timers, devices and the CPU-clocked RSP advance through them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct CpuStall {
    pub(crate) pending: u32,
}
