//! Nominal VR4300 pipeline stalls for cold cartridge execution.
//!
//! Each cost is the ticks owed after the instruction's own tick.
//! Base memory costs are the pinned CEN64 VR4300 model's interlock constants
//! (`cycles_to_stall`); see the architecture guide's CPU clock section for
//! their provenance and status.

// NEC table 3-12 includes the producer's own tick. The whole pipeline
// waits, including instructions independent of HI and LO.
pub(crate) const MULTIPLY_WORD: u32 = 5 - 1;
pub(crate) const MULTIPLY_DOUBLEWORD: u32 = 8 - 1;
pub(crate) const DIVIDE_WORD: u32 = 37 - 1;
pub(crate) const DIVIDE_DOUBLEWORD: u32 = 69 - 1;

/// MTC0 and DMTC0 take two clocks in nemu64-test's single-instruction
/// probes, even for read-only Random. Count has its own divider timing.
pub(crate) const COP0_WRITE: u32 = 2 - 1;

/// One extra clock for an immediate GPR dependency after MFC0/DMFC0
/// or a cached integer load. NEC 4.6.5 places it beyond a D-cache miss.
pub(crate) const READ_INTERLOCK: u32 = 1;

pub(crate) enum GprRead {
    Load,
    Cop0,
}

impl GprRead {
    /// nemu64-test's CPURegisterDependency probes compare instruction
    /// fields even when they select an operation or a destination.
    pub(crate) fn interlocks(self, word: u32, register: usize) -> bool {
        let rs = ((word >> 21) & 31) as usize;
        let rt = ((word >> 16) & 31) as usize;
        if register == 0 || (rs != register && rt != register) {
            return false;
        }
        // Only the integer ALU family is qualified after COP0 reads.
        // Extending the load rule to MFC0 Count followed by BEQ moves
        // the polling loop out of phase in Compare (signalling 2).
        let load = matches!(self, Self::Load);
        match word >> 26 {
            0 => match word & 63 {
                0 | 2 | 3 => rs == 0,
                4 | 6 | 7 | 0x20..=0x27 | 0x2a..=0x2f => word & 0x7c0 == 0,
                8 => load && word & 0x001f_ffc0 == 0, // JR
                9 => load && word & 0x001f_07c0 == 0, // JALR
                0x10..=0x13 | 0x18..=0x1f => {
                    load && crate::integer_ir::HiLoOperation::decode(word).is_some()
                }
                0x30..=0x34 | 0x36 => load, // register trap
                _ => crate::integer_ir::DoublewordShift::decode(word).is_some(),
            },
            8..=14 | 0x18 | 0x19 => true,
            0x0f => rs == 0, // LUI
            _ if !load => false,
            // REGIMM. Of the link branches only BGEZAL accepts RA as rs.
            1 => match rt {
                0..=3 | 8..=12 | 14 | 0x11 => true,
                0x10 | 0x12 | 0x13 => rs != 31,
                _ => false,
            },
            4 | 5 | 0x14 | 0x15 => true,    // BEQ, BNE and likely forms
            6 | 7 | 0x16 | 0x17 => rt == 0, // BLEZ, BGTZ and likely forms
            0x10 => crate::cop0::Cop0Move::decode(word).is_some(),
            0x2f => rt == 5, // CACHE Index Load Tag D
            // Integer loads and stores, including merges and LL/SC.
            0x1a | 0x1b | 0x20..=0x2e | 0x30 | 0x34 | 0x37 | 0x38 | 0x3c | 0x3f => true,
            // COP1 compares only the GPR field.
            0x11 => rt == register && crate::cop1::Cop1Transfer::decode(word).is_some(),
            0x31 | 0x35 | 0x39 | 0x3d => rs == register,
            _ => false,
        }
    }
}

/// Clocks for measured decode and software exceptions. JustFire
/// measures five, including one clock outside the faulting instruction.
pub(crate) const EARLY_EXCEPTION: u32 = 5 - 1;

/// JustFire reports six for overflow, taken traps and tested load faults.
/// The opening Count read and call less the harness adjustment contribute one.
pub(crate) const INTEGER_FAULT: u32 = 6 - 1;

/// Base interlock for any uncached access (CEN64 `MEMORY_WORD_DELAY`).
/// An idle ROM data read can take longer under the live PI domain timing.
pub(crate) const UNCACHED_ACCESS: u32 = 38;
/// Settled PIF RAM word load. Accu64's warmed probes take about
/// 1,000 Count at two CPU ticks per Count, including the issue tick.
pub(crate) const PIF_RAM_LOAD: u32 = 2_000 - 1;
/// Accu64 #1528: each additional explicit Fill I costs 22 Count
/// over the NOP loop. The fixed burst overhead remains unmodeled.
pub(crate) const EXPLICIT_INSTRUCTION_FILL: u32 = 44;
/// One instruction-cache line fill on a fetch miss (CEN64
/// `ICACHE_ACCESS_DELAY`, 50 - 2).
pub(crate) const INSTRUCTION_LINE_FILL: u32 = 48;
/// Accu64 #1524 measures 2,300 Count for a warm four-instruction
/// loop over 511 other indices. (2 * 2,300 - 1) / 511 = 9 clocks
/// per lap, including the four issue clocks.
pub(crate) const INSTRUCTION_INDEX_INVALIDATE: u32 = 9 - 4;
/// One data-cache line fill on a load or store miss (CEN64
/// `DCACHE_ACCESS_DELAY`, 46 - 2).
pub(crate) const DATA_LINE_FILL: u32 = 44;
/// Dirty victim or Hit Writeback D without invalidation. CEN64 writes
/// the victim inside the fill's interlock. Like ares, charge it separately
/// at CEN64's fill magnitude.
pub(crate) const DATA_LINE_WRITE_BACK: u32 = 44;
/// nemu64-test measures seven clocks for an independent warm LD
/// followed by Index Load Tag D. One belongs to LD.
pub(crate) const DATA_INDEX_LOAD_TAG: u32 = 6 - 1;

/// Uncontended D-cache Index Writeback Invalidate or a matching Hit
/// Writeback Invalidate. Accu64 #32 measures ten clocks per clean
/// four-instruction lap. In #1418–1420 two clean hits add six Count
/// over NOPs, plus two Count for each dirty line.
pub(crate) fn data_write_back_invalidate(dirty: bool) -> u32 {
    let clean = 10 - 4;
    if dirty { clean + 4 } else { clean }
}

/// Ticks owed by a retirement or timed exception delivery. No instruction
/// issues and no interrupt is taken until they elapse. Timers, devices
/// and the CPU-clocked RSP advance through them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CpuStall {
    pub(crate) pending: u32,
    /// Encoded fd from the immediately preceding retiring computation.
    pub(crate) cop1_result: Option<u8>,
    /// MFC0 Count destination that advances by one after its immediate
    /// consumer uses the earlier sample. Survives the interlock itself.
    pub(crate) count_writeback: Option<u8>,
}

impl CpuStall {
    pub(crate) fn retire(&mut self, word: u32, accrued: u32) {
        self.pending = accrued;
        let producer = self.cop1_result.take();
        // Among successfully retired instructions, only COP1 computations
        // and comparisons have the COP1 opcode and the high fmt bit set.
        if word & 0xfe00_0000 != 0x4600_0000 {
            return;
        }
        let fs = ((word >> 11) & 31) as u8;
        let ft = ((word >> 16) & 31) as u8;
        // Even unary consumers participate via encoded ft. A match on
        // both fields still stalls once. WAW alone has no interlock.
        if producer == Some(fs) || producer == Some(ft) {
            self.pending += 1;
        }
        // Comparisons write the condition bit, not an FPR.
        if word & 0x30 != 0x30 {
            self.cop1_result = Some(((word >> 6) & 31) as u8);
        }
    }
}
