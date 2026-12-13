//! Nominal VR4300 memory stall time for cold cartridge execution.
//!
//! Each cost is the ticks an access owes after the instruction's own tick.
//! The base costs are the pinned CEN64 VR4300 model's interlock constants
//! (`cycles_to_stall`); see the architecture guide's CPU clock section for
//! their provenance and status.

/// Base interlock for any uncached access (CEN64 `MEMORY_WORD_DELAY`).
/// An idle ROM data read can take longer under the live PI domain timing.
pub(crate) const UNCACHED_ACCESS: u32 = 38;
/// Settled PIF RAM word load. Accu64's warmed probes take about
/// 1,000 Count at two CPU ticks per Count, including the issue tick.
pub(crate) const PIF_RAM_LOAD: u32 = 2_000 - 1;
/// One instruction-cache line fill on a fetch miss (CEN64
/// `ICACHE_ACCESS_DELAY`, 50 - 2).
pub(crate) const INSTRUCTION_LINE_FILL: u32 = 48;
/// One data-cache line fill on a load or store miss (CEN64
/// `DCACHE_ACCESS_DELAY`, 46 - 2).
pub(crate) const DATA_LINE_FILL: u32 = 44;
/// Dirty victim or explicit D-cache hit write-back. CEN64 writes
/// the victim inside the fill's interlock; ares charges it separately, as
/// here, at CEN64's fill magnitude.
pub(crate) const DATA_LINE_WRITE_BACK: u32 = 44;

/// The stall model's state: the ticks still owed by the last retired
/// instruction. No instruction issues and no interrupt is taken until they
/// elapse; timers, devices and the CPU-clocked RSP advance through them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CpuStall {
    pub(crate) pending: u32,
}
