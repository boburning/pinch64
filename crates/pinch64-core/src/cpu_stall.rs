//! Nominal VR4300 pipeline stalls for cold cartridge execution.
//!
//! Costs are in addition to the instruction's own tick. Usually paid
//! after retirement, instruction refills can also delay a Count read.
//! Base memory costs are the pinned CEN64 VR4300 model's interlock constants
//! (`cycles_to_stall`); see the architecture guide's CPU clock section for
//! their provenance and status.

use crate::{dp::contention::MAX_FILL_WAIT, ri::RowAccess};

// NEC table 3-12 includes the producer's own tick. The whole pipeline
// waits, including instructions independent of HI and LO.
pub(crate) const MULTIPLY_WORD: u32 = 5 - 1;
pub(crate) const MULTIPLY_DOUBLEWORD: u32 = 8 - 1;
pub(crate) const DIVIDE_WORD: u32 = 37 - 1;
pub(crate) const DIVIDE_DOUBLEWORD: u32 = 69 - 1;

/// MTC0 and DMTC0 take two clocks in nemu64-test's single-instruction
/// probes, even for read-only Random. Count has its own divider timing.
pub(crate) const COP0_WRITE: u32 = 2 - 1;

/// A cached LWC1 pair matched by `lwc1_interlocks` or an immediate
/// GPR dependency after MFC0/DMFC0,
/// an integer load from cache or SP local memory, or an RCP register or idle
/// RDRAM word load.
/// NEC 4.6.5 places it beyond a D-cache miss.
pub(crate) const READ_INTERLOCK: u32 = 1;

/// NEC §4.6.7. A cached store still uses the data array during WB,
/// even after a miss. An adjacent data access waits for that port.
pub(crate) const DATA_CACHE_BUSY: u32 = 1;

/// Accu64 IRB1: removing the adjacent independent SW from 32 clean
/// LW misses saves 46–49 Count after subtracting the warm controls.
pub(crate) const REFILL_BEFORE_STORE: u32 = 3;

/// Alignment required before the successor can use the data cache.
/// Left/right merges translate the original byte, even when unaligned.
pub(crate) fn data_transfer(opcode: u32) -> Option<(crate::Access, u64)> {
    use crate::Access::{Load, Store};
    Some(match opcode {
        0x1a | 0x1b | 0x20 | 0x22 | 0x24 | 0x26 => (Load, 1),
        0x21 | 0x25 => (Load, 2),
        0x23 | 0x27 | 0x30 | 0x31 => (Load, 4),
        0x34 | 0x35 | 0x37 => (Load, 8),
        0x28 | 0x2a | 0x2c..=0x2e => (Store, 1),
        0x29 => (Store, 2),
        0x2b | 0x38 | 0x39 => (Store, 4),
        0x3c | 0x3d | 0x3f => (Store, 8),
        _ => return None,
    })
}

/// Adjacent to a cached LWC1, compare the encoded FPR fields. Accu64
/// CLS1 measures same-destination LWC1, DTI1 a read by MFC1 and CLA1
/// the last load before ADD.S or MUL.S. FPR zero is a real register.
pub(crate) fn lwc1_interlocks(word: u32, register: usize) -> bool {
    let ft = (word as usize >> 16) & 31;
    let fs = (word as usize >> 11) & 31;
    if word >> 26 == 0x31 {
        ft == register
    } else if word & 0xffe0_07ff == 0x4400_0000 {
        fs == register
    } else {
        matches!(word & 0xffe0_003f, 0x4600_0000 | 0x4600_0002)
            && (fs == register || ft == register)
    }
}

pub(crate) enum GprRead {
    Load,
    Cop0,
    /// Word read of Count. CTR1 also covers SW as a consumer.
    Count,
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
        // Extending the load rule to MFC0 Count followed by BEQ moves
        // the polling loop out of phase in Compare (signalling 2).
        let load = matches!(self, Self::Load);
        match word >> 26 {
            0 => match word & 63 {
                0 | 2 | 3 => rs == 0 || load,
                0x0f => load && crate::integer_ir::sync_encoding(word),
                4 | 6 | 7 | 0x20..=0x27 | 0x2a..=0x2f => word & 0x7c0 == 0,
                8 => load && word & 0x001f_ffc0 == 0, // JR
                9 => load && word & 0x001f_07c0 == 0, // JALR
                0x10..=0x13 | 0x18..=0x1f => {
                    load && crate::integer_ir::HiLoOperation::decode(word).is_some()
                }
                0x30..=0x34 | 0x36 => load, // register trap
                _ => crate::integer_ir::DoublewordShift::decode(word, load).is_some(),
            },
            8..=14 | 0x18 | 0x19 => true,
            0x0f => rs == 0 || load, // LUI: extra rs is measured only after a load.
            // The address is independent. Ordinary issue also checks the
            // data hit. Projections must decline the potential writeback.
            0x2b if matches!(self, Self::Count) => rt == register && rs != register,
            _ if !load => false,
            // REGIMM. Of the link branches only BGEZAL accepts RA as rs.
            1 => match rt {
                0..=3 | 8..=12 | 14 | 0x11 => true,
                0x10 | 0x12 | 0x13 => rs != 31,
                _ => false,
            },
            4..=7 | 0x14..=0x17 => true, // branches including extra rt on BLEZ/BGTZ
            0x10 => crate::cop0::Cop0Move::decode(word).is_some(),
            0x2f => rt == 5, // CACHE Index Load Tag D
            // COP1 compares only the GPR field.
            0x11 => rt == register && crate::cop1::Cop1Transfer::decode(word).is_some(),
            0x31 | 0x35 | 0x39 | 0x3d => rs == register,
            // Integer loads and stores, including merges and LL/SC.
            opcode => data_transfer(opcode).is_some(),
        }
    }
}

/// Clocks for measured decode and software exceptions. JustFire
/// measures five, including one clock outside the faulting instruction.
pub(crate) const EARLY_EXCEPTION: u32 = 5 - 1;

/// JustFire reports six for overflow, taken traps and faulting transfers.
/// The opening Count read and call less the harness adjustment contribute one.
pub(crate) const INTEGER_FAULT: u32 = 6 - 1;

/// Idle uncached RDRAM word read. Pinned nemu64-test measures a
/// 32-PClock median with VI disabled, including the issue clock.
/// Accu64 #1473: a dependent LW takes 17–18 Count on the primed
/// page and 21–22 after a prime on the adjacent page.
pub(crate) fn rdram_word_read(row: Option<RowAccess>) -> u32 {
    match row {
        Some(RowAccess::Change | RowAccess::ChangeAfterWriteBack) => 40 - 1,
        _ => 32 - 1,
    }
}

/// Base uncached interlock outside buffered stores (CEN64 `MEMORY_WORD_DELAY`).
/// An idle ROM data read can take longer under the live PI domain timing.
pub(crate) const UNCACHED_ACCESS: u32 = 38;
/// Accu64 #1491: 128 additional opcodes in idle SP memory cost about
/// 1,920 Count. Include one issue tick per instruction.
pub(crate) const SP_LOCAL_FETCH: u32 = 30 - 1;
/// Settled PIF RAM word load. Accu64's warmed probes take about
/// 1,000 Count at two CPU ticks per Count, including the issue tick.
pub(crate) const PIF_RAM_LOAD: u32 = 2_000 - 1;
/// Accu64 #1528: each additional explicit Fill I costs 22 Count
/// over the NOP loop. The fixed burst overhead remains unmodeled.
pub(crate) const EXPLICIT_INSTRUCTION_FILL: u32 = 44;
/// Accu64 ID 39: branching into a cold line adds about 22 Count
/// at every word offset. #1524 finds the same cost on self-invalidation.
pub(crate) const INSTRUCTION_LINE_FILL: u32 = 44;
/// Whether `cost` is an instruction line fill's, with or without a wait for the
/// RDP.
pub(crate) fn instruction_fill(cost: u32) -> bool {
    (INSTRUCTION_LINE_FILL..=INSTRUCTION_LINE_FILL + MAX_FILL_WAIT).contains(&cost)
}
/// Accu64 #1524 measures 2,300 Count for a warm four-instruction
/// loop over 511 other indices. (2 * 2,300 - 1) / 511 = 9 clocks
/// per lap, including the four issue clocks.
pub(crate) const INSTRUCTION_INDEX_INVALIDATE: u32 = 9 - 4;
/// nemu64-test measures seven clocks for Index Load Tag I and Index Store
/// Tag I.
const INSTRUCTION_INDEX_TAG: u32 = 7 - 1;
/// nemu64-test measures six clocks for Hit Invalidate I and Hit Writeback I
/// that miss. A hit of the latter is not measured and takes the same.
pub(crate) const INSTRUCTION_HIT_OPERATION: u32 = 6 - 1;
/// Accu64 HCM1. Thirteen matching Hit Invalidate I take 13 more Count than
/// thirteen that miss.
pub(crate) const INSTRUCTION_LINE_INVALIDATE: u32 = INSTRUCTION_HIT_OPERATION + 2;

/// Admit on the nearest RCP edge, then resume on or after return.
/// Only the phase within a three-CPU-clock period matters.
fn rcp_service_ticks(now: u64, rcp_clocks: u32) -> u32 {
    let phase = (now % 3) as u32;
    let admission = (phase * 2 + 1) / 3;
    ((admission + rcp_clocks) * 3).div_ceil(2) - phase
}

/// The warm uncached word read service of an RCP port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RcpReadPort {
    /// Accu64 SPR1: isolated SP_STATUS and SP_DMA_BUSY reads take
    /// 26, 26 and 27 CPU clocks including four issues and a use wait.
    SpStatus,
    SpDmaBusy,
    /// SPR1: the same bracket takes 32, 32 and 33 in DMEM and IMEM.
    SpLocal,
    /// Accu64 #1531. A dependent DPC_CURRENT read adds 22–23 CPU
    /// clocks over a register copy. Allow one for the load interlock.
    Dpc,
    /// Accu64 #1400 and #1401. One VI_CURRENT, VI_WIDTH, AI_LEN or
    /// AI_STATUS read adds 10–12 Count over an ALU instruction (median
    /// bands; single samples reach 13).
    VideoOrAudio,
    /// Accu64 #559 v1. An SI_STATUS read with a dependent OR takes
    /// 12–15 Count between MFC0 stamps, idle or behind a posted PIF
    /// write. In that bracket a DPC read took 12–13 (RDO1; 12–15 in
    /// unscored pilots), and this service gives 12–13.
    Serial,
    /// Accu64 PRP1/PDR1: warm PI address, status and timing-register
    /// reads add 21–22 CPU clocks with a three-clock period.
    Peripheral,
    /// Accu64 #1400. One MI_VERSION read adds 5–6 Count and two add
    /// 11–12. With the DPC edge rounding no whole number of RCP clocks
    /// fits both at every phase. A fixed 11 CPU clocks does, and is the
    /// only fixed cost that gives both observed one-read values.
    Mips,
}

impl RcpReadPort {
    /// Extra CPU clocks beyond issue, without the load interlock.
    pub(crate) fn word_read(self, now: u64) -> u32 {
        match self {
            Self::Dpc
            | Self::VideoOrAudio
            | Self::Serial
            | Self::Peripheral
            | Self::SpStatus
            | Self::SpDmaBusy => rcp_service_ticks(now, 14),
            Self::SpLocal => rcp_service_ticks(now, 18),
            Self::Mips => 11,
        }
    }
}

/// A CPU word command has already updated SP_STATUS. Only a nearby
/// read of that register must wait before starting its usual service.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SpStatusWrite {
    at: u64,
    clocks: u8,
}

impl SpStatusWrite {
    // Accu64 RSB1: an LW three clocks after SW adds about two Count.
    // With a return branch and slot it adds about one, and one more
    // independent instruction puts it back in the isolated window.
    const SERVICE: u8 = 6;

    pub(crate) fn post(&mut self, now: u64) {
        self.at = now;
        self.clocks = Self::SERVICE;
    }

    pub(crate) fn remaining(self, now: u64) -> u8 {
        u64::from(self.clocks).saturating_sub(now - self.at) as u8
    }

    pub(crate) fn readback(self, now: u64) -> u32 {
        let wait = u32::from(self.remaining(now));
        // Only the phase is needed. Do not wrap the guest clock.
        wait + RcpReadPort::SpStatus.word_read(now % 3 + u64::from(wait))
    }

    pub(crate) fn valid(clocks: u8, now: u64, timed_sp: bool) -> bool {
        // The store's issue tick has already elapsed at any cut.
        clocks == 0
            || timed_sp && clocks < Self::SERVICE && now >= u64::from(Self::SERVICE - clocks)
    }

    pub(crate) fn restore(at: u64, clocks: u8) -> Self {
        if clocks == 0 {
            Self::default()
        } else {
            Self { at, clocks }
        }
    }
}

const ROW_HIT_RCP: u32 = 22;
const ISOLATED_STORE_FILL: u32 = 45;

/// Extra CPU clocks beyond issue. The quiet Accu64 #781–795 streams
/// fit 22 RCP clocks on the same row and 27 on a change. Unknown history
/// keeps the isolated #789 measurement. The picture-line term is nominal.
pub(crate) fn load_fill(
    admission: u64,
    wait: u32,
    row: Option<RowAccess>,
    replacing: bool,
    picture_line: bool,
) -> u32 {
    // The interleaved walks fill invalid indices. For an actual change
    // with a clean victim retain the nemu64-test conflict calibration.
    let service = match row {
        Some(RowAccess::Hit) => wait + rcp_service_ticks(admission, ROW_HIT_RCP),
        // At 26 Count separation #1362 measures 32 Count including
        // the wait. At 34 Count and after a long gap it takes 24 Count.
        // The four-clock warm bracket leaves a floor of 44 extra clocks.
        Some(RowAccess::ChangeAfterWriteBack) => (wait + 41).max(2 * 24 - 4),
        Some(RowAccess::Change) if !replacing => wait + rcp_service_ticks(admission, 27),
        _ => wait + 41,
    };
    service + u32::from(picture_line)
}

/// Accu64 #1490: a clean SB miss adds 45 clocks to both the spaced
/// and adjacent arms. The 128-line #716–730 stores fit three more
/// RCP ticks than loads on the same row.
pub(crate) fn clean_store_fill(now: u64, row: Option<RowAccess>) -> u32 {
    if row == Some(RowAccess::Hit) {
        rcp_service_ticks(now, 25)
    } else {
        ISOLATED_STORE_FILL
    }
}

/// Bounds every data line service: the longest dirty refill wait (half of
/// `u8::MAX` halves), the longest fill service, a visible picture line, a
/// refill before a store and the wait for the RDP. Generated blocks reserve it before a fill.
pub(crate) const MAX_DATA_LINE_STALL: u32 =
    (u8::MAX as u32).div_ceil(2) + ISOLATED_STORE_FILL + 1 + REFILL_BEFORE_STORE + MAX_FILL_WAIT;

/// Other data-cache fills (CEN64 `DCACHE_ACCESS_DELAY`, 46 - 2).
pub(crate) const DATA_LINE_FILL: u32 = 44;
/// Fallback dirty victim. CEN64 writes the victim inside the fill's
/// interlock. Like ares, charge it separately at CEN64's fill magnitude.
pub(crate) const DATA_LINE_WRITE_BACK: u32 = 44;
/// nemu64-test measures seven clocks for an independent warm LD
/// followed by Index Load Tag D. One belongs to LD. Alone, Index Load Tag D
/// and Index Store Tag D each take six.
const DATA_INDEX_TAG: u32 = 6 - 1;
/// The stall of Index Load Tag or Index Store Tag (4, 5, 8 and 9). Odd
/// operations select the data cache.
pub(crate) const fn index_tag(operation: usize) -> u32 {
    if operation & 1 == 0 {
        INSTRUCTION_INDEX_TAG
    } else {
        DATA_INDEX_TAG
    }
}

/// nemu64-test measures five clocks for each D-cache hit operation that
/// misses and for Index Writeback Invalidate D of an invalid line.
pub(crate) const DATA_LINE_ABSENT: u32 = 5 - 1;
/// nemu64-test measures seven clocks for Create Dirty Exclusive D of a clean
/// line, as Accu64 does for both writeback invalidates of one and for
/// Create Dirty Exclusive D of an invalid line (#1668).
pub(crate) const DATA_LINE_PRESENT: u32 = 7 - 1;
/// Accu64 #1668 measures five clocks for Create Dirty Exclusive D of a dirty
/// line.
pub(crate) const DATA_LINE_KEPT_DIRTY: u32 = 5 - 1;

/// Accu64 HWI1. A matching Hit Writeback D takes the five clocks of a miss
/// if the line is clean and six more if it is dirty.
pub(crate) const fn data_write_back(dirty: bool) -> u32 {
    if dirty {
        DATA_LINE_ABSENT + 6
    } else {
        DATA_LINE_ABSENT
    }
}

/// Uncontended D-cache Index Writeback Invalidate of a valid line or a
/// matching Hit Writeback Invalidate. Accu64 #32 measures ten clocks per clean
/// four-instruction lap. In #1418–1420 two clean hits add six Count
/// over NOPs, plus two Count for each dirty line.
pub(crate) const fn data_write_back_invalidate(dirty: bool) -> u32 {
    if dirty {
        DATA_LINE_PRESENT + 4
    } else {
        DATA_LINE_PRESENT
    }
}

/// Admission pressure between explicit writebacks of dirty lines, by index
/// or by hit. The line is already published. Keep only the amount of
/// service yet to elapse, aging it across other work and idle skips.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct IndexWriteback {
    at: u64,
    clocks: u8,
}

impl IndexWriteback {
    // Accu64 #1361 v4, blank H_START. From four to sixteen adjacent
    // dirty indices, 84 additional Count over clean gives 7 + 2*84/12
    // clocks per index. The first four dirty lines cost 10 Count over
    // clean, four clocks beyond the uncontended cost. Thus the first
    // three can leave 3*(21-11) - 4 clocks overlapped at admission.
    const SERVICE: u8 = 21;
    // Hit operations share this by inference. It agrees with HWI1, where
    // three other instructions per line leave 3*(21-14) clocks and four
    // adjacent dirty hits cost no more than four spaced ones.
    const OVERLAP: u8 = 26;
    const ISSUE: u8 = 1 + data_write_back_invalidate(true) as u8;
    const MAX_AT_ISSUE: u8 = {
        // Every writeback that posts takes at least this long.
        assert!(data_write_back(true) >= data_write_back_invalidate(true));
        Self::OVERLAP + Self::SERVICE - Self::ISSUE
    };

    pub(crate) fn remaining(self, now: u64) -> u8 {
        u64::from(self.clocks).saturating_sub(now - self.at) as u8
    }

    pub(crate) fn post(&mut self, now: u64) -> u32 {
        let ahead = self.remaining(now);
        debug_assert!(ahead <= Self::MAX_AT_ISSUE);
        self.at = now;
        self.clocks = ahead + Self::SERVICE;
        u32::from(ahead.saturating_sub(Self::OVERLAP))
    }

    pub(crate) fn valid(clocks: u8, stall: Option<CpuStall>) -> bool {
        let Some(stall) = stall else {
            return clocks == 0;
        };
        // One tick has already elapsed at retirement. Any excess over
        // the next issue limit must drain within the pending stall.
        clocks < Self::MAX_AT_ISSUE + Self::SERVICE
            && u32::from(clocks.saturating_sub(Self::MAX_AT_ISSUE)) <= stall.pending
    }

    pub(crate) fn restore(at: u64, clocks: u8) -> Self {
        if clocks == 0 {
            Self::default()
        } else {
            Self { at, clocks }
        }
    }
}

/// Age a relative half-clock deadline in guest time, including idle skips.
fn elapsed_halves(start: u64, now: u64) -> u8 {
    (now - start).saturating_mul(2).min(u64::from(u8::MAX)) as u8
}

/// A dirty replacement returns the requested bytes before the next D-cache
/// fill can start. Only a timing reservation. Memory effects stay at issue.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DirtyRefill {
    at: u64,
    halves: u8,
}

impl DirtyRefill {
    // Accu64 #1472. Between the eighth and 64th lines the CPU takes
    // 1974 or 1470 Count, i.e. 47 or 35 RCP clocks per replacement.
    const SAME_BANK: u8 = 47 * 3;
    const OTHER_BANK: u8 = 35 * 3;
    // The next issue must have paid at least the prior load and its issue
    // tick. Retain a possible half clock between consecutive admissions.
    const MAX_TAIL: u8 = Self::SAME_BANK - 2 - 3 * ROW_HIT_RCP as u8;

    pub(crate) fn remaining(self, now: u64) -> u8 {
        self.halves.saturating_sub(elapsed_halves(self.at, now))
    }

    pub(crate) fn wait(self, now: u64) -> u32 {
        u32::from(self.remaining(now).div_ceil(2))
    }

    pub(crate) fn reserve(
        &mut self,
        now: u64,
        row: Option<RowAccess>,
        same_bank: bool,
        store: bool,
    ) -> u32 {
        let ahead = self.remaining(now);
        debug_assert!(ahead <= Self::MAX_TAIL);
        self.at = now;
        self.halves = ahead
            + if same_bank {
                Self::SAME_BANK
            } else {
                Self::OTHER_BANK
            };
        let wait = u32::from(ahead.div_ceil(2));
        let admission = now.saturating_add(u64::from(wait));
        match (store, same_bank) {
            (false, _) => load_fill(admission, wait, row, true, false),
            (true, true) => wait + ISOLATED_STORE_FILL,
            // The two separated first lines together save 1–5 Count
            // (#1472). One Count per line also fits both later cuts.
            (true, false) => wait + ISOLATED_STORE_FILL - 2,
        }
    }

    pub(crate) fn valid(halves: u8, stall: Option<CpuStall>) -> bool {
        let Some(stall) = stall else {
            return halves == 0;
        };
        halves <= Self::SAME_BANK + Self::MAX_TAIL - 2
            && u32::from(halves.saturating_sub(Self::MAX_TAIL).div_ceil(2)) <= stall.pending
    }

    pub(crate) fn restore(at: u64, halves: u8) -> Self {
        if halves == 0 {
            Self::default()
        } else {
            Self { at, halves }
        }
    }
}

/// CPU timing for uncached RDRAM stores. The bytes already live in RAM.
/// Four FIFO service deadlines, oldest first, in half CPU clocks from
/// `at`. Age them on use so idle skips and stalls need no ticking hook.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StoreBuffer {
    at: u64,
    ends: [u8; 4],
}

impl StoreBuffer {
    // Accu64 #1514 and #930 imply a first vacancy at ~6 clocks and
    // another every 16.5 clocks under sustained SW. A 62.5 MHz bus
    // cycle spans three half clocks. SD needs one more data cycle.
    const WORD: u8 = 11 * 3;
    const DOUBLE: u8 = 12 * 3;
    // A slot can be reused before service finishes. Four bus cycles
    // to the first SW vacancy leaves seven cycles of service in flight.
    const OVERLAP: u8 = 7 * 3;

    /// At most one complete service interval before the next slot.
    pub(crate) const MAX_WAIT: u64 = (Self::DOUBLE / 2) as u64;

    pub(crate) fn remaining(self, now: u64) -> [u8; 4] {
        let elapsed = elapsed_halves(self.at, now);
        self.ends.map(|end| end.saturating_sub(elapsed))
    }

    pub(crate) fn restore(at: u64, ends: [u8; 4]) -> Self {
        // An empty queue has no time origin. In particular the untimed
        // M1 codec can later rewind the CPU without any store state.
        if ends == [0; 4] {
            Self::default()
        } else {
            Self { at, ends }
        }
    }

    pub(crate) fn valid(ends: [u8; 4], stall: Option<CpuStall>) -> bool {
        let Some(stall) = stall else {
            return ends == [0; 4];
        };
        // A just-retired store may still owe up to two admissions.
        // After those stalls, the head can be at most one transfer
        // beyond the point where the last slot became available.
        let waits = u64::from(stall.pending).min(2 * Self::MAX_WAIT);
        ends[0] <= Self::OVERLAP + Self::DOUBLE + (2 * waits) as u8
            && ends.windows(2).all(|pair| {
                if pair[0] == 0 {
                    pair[1] <= Self::DOUBLE
                } else {
                    matches!(
                        pair[1].checked_sub(pair[0]),
                        Some(Self::WORD | Self::DOUBLE)
                    )
                }
            })
    }

    fn wait(end: u8) -> u32 {
        u32::from(end.saturating_sub(Self::OVERLAP).div_ceil(2))
    }

    pub(crate) fn idle(self, now: u64) -> bool {
        self.remaining(now)[3] == 0
    }

    pub(crate) fn read_wait(self, now: u64) -> u32 {
        Self::wait(self.remaining(now)[3])
    }

    /// Return the interlock owed after this successful store. An uncached
    /// five- to seven-byte merge uses two requests (NEC §12.6.3).
    pub(crate) fn post(&mut self, now: u64, bytes: usize) -> u32 {
        self.ends = self.remaining(now);
        self.at = now;
        if (5..8).contains(&bytes) {
            self.push(Self::WORD);
        }
        self.push(if bytes == 8 { Self::DOUBLE } else { Self::WORD })
    }

    fn push(&mut self, service: u8) -> u32 {
        let wait = Self::wait(self.ends[0]);
        let [_, b, c, d] = self.ends;
        self.ends = [b, c, d, d + service];
        wait
    }
}

/// An uncached data read has reached the DMEM port. Its instruction
/// has already been fetched and may itself be overwritten by DMA.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DmemRead {
    pub(crate) instruction: u32,
    pub(crate) fetch_cost: u32,
}

impl DmemRead {
    pub(crate) fn valid(self) -> bool {
        matches!(
            self.instruction >> 26,
            0x20 | 0x21 | 0x23..=0x25 | 0x27 | 0x31
        ) && (matches!(self.fetch_cost, 0 | UNCACHED_ACCESS) || instruction_fill(self.fetch_cost))
    }
}

/// CPU pipeline state. No new instruction issues or interrupt is taken
/// during a pending stall or held read. Timers, devices and the CPU-clocked
/// RSP keep running.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CpuStall {
    /// Ticks owed by retirement, a Count refill or timed exception delivery.
    pub(crate) pending: u32,
    /// Encoded fd from the immediately preceding retiring computation.
    pub(crate) cop1_result: Option<u8>,
    /// MFC0 Count destination that advances by one after its immediate
    /// consumer uses the earlier sample. Survives the interlock itself.
    pub(crate) count_writeback: Option<u8>,
    /// The next instruction was fetched before Index Invalidate I retired.
    /// Its bytes remain in the invalid line until this instruction issues.
    pub(crate) invalidated_fetch: bool,
    /// A COP0 write exposed a pending interrupt. Issue one instruction
    /// before testing the live lines again, even after a request cut.
    pub(crate) interrupt_delay: bool,
    /// Waiting for a DMA owner, before retirement or destination write.
    pub(crate) dmem_read: Option<DmemRead>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_read_accepts_a_fetch_that_waited_for_the_rdp() {
        let read = |fetch_cost| DmemRead {
            instruction: 0x8c00_0000,
            fetch_cost,
        };
        for cost in [0, 44, 49, 50] {
            assert!(read(cost).valid(), "{cost}");
        }
        assert!(!read(43).valid());
        assert!(!read(51).valid());
    }

    #[test]
    fn no_data_line_service_exceeds_the_block_reservation() {
        let rows = [
            None,
            Some(RowAccess::Hit),
            Some(RowAccess::Change),
            Some(RowAccess::ChangeAfterWriteBack),
        ];
        let longest_wait = u32::from(u8::MAX.div_ceil(2));
        for now in 0..3 {
            for row in rows {
                let store = longest_wait + clean_store_fill(now, row);
                assert!(store + MAX_FILL_WAIT <= MAX_DATA_LINE_STALL);
                for (replacing, picture_line) in [(false, false), (true, true)] {
                    let load = load_fill(now, longest_wait, row, replacing, picture_line);
                    assert!(load + REFILL_BEFORE_STORE + MAX_FILL_WAIT <= MAX_DATA_LINE_STALL);
                }
            }
        }
        const { assert!(DATA_LINE_FILL + DATA_LINE_WRITE_BACK + MAX_FILL_WAIT <= MAX_DATA_LINE_STALL) };
    }
}
