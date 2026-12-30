// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU and RSP execution for the opt-in headless research runtime.
//! The caller owns the guest state, instruction budget and reference step.

#![deny(unsafe_code)]

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
compile_error!("the research interpreters require Linux x86-64");

pub mod compile;
#[allow(unsafe_code)]
mod ffi;
pub mod learn;
mod native;
mod region;
pub mod rsp;
pub mod timing;

use region::PAGE;

/// Host CPU time for the command-line trial. Never a guest clock or an
/// input to execution. A missing reading leaves timing out of the result.
pub fn thread_cpu_time() -> Option<std::time::Duration> {
    use rustix::time::{ClockId, DynamicClockId, clock_gettime_dynamic};
    clock_gettime_dynamic(DynamicClockId::Known(ClockId::ThreadCPUTime))
        .ok()?
        .try_into()
        .ok()
}

const NO_READ: u32 = 1;
const NO_WRITE: u32 = 2;
const REFUSE: u32 = NO_READ | NO_WRITE;
const UNFILLED: u32 = REFUSE | 4;

/// The caller can withhold an access altogether, or for deferred drawing.
/// In the latter case `clear` decides for the particular doubleword.
#[derive(Clone, Copy)]
pub enum Access {
    Ready,
    Refuse,
    Deferred,
}

impl Access {
    fn flags(self, refuse: u32) -> u32 {
        match self {
            Self::Ready => 0,
            Self::Refuse => refuse,
            Self::Deferred => refuse | (refuse << 3),
        }
    }
}

/// A whole page of installed RDRAM, as seen through a virtual mapping.
#[derive(Clone, Copy)]
pub struct Page {
    pub physical: u32,
    pub read: Access,
    pub write: Access,
}

impl Page {
    fn entry(self, bytes: u32) -> u32 {
        if !self.physical.is_multiple_of(PAGE as u32) || self.physical >= bytes {
            return REFUSE;
        }
        self.physical | self.read.flags(NO_READ) | self.write.flags(NO_WRITE)
    }
}

/// COP0 state for the moves of Status that a burst may run: those that only
/// enable or disable interrupts and let none in.
pub struct Interrupts<'a> {
    pub status: &'a mut u32,
    /// What MTC0 last wrote to COP0.
    pub write_latch: &'a mut u64,
    /// With the pending bits of this burst. They must not change within it.
    pub cause: u32,
}

/// State borrowed for one CPU request. On return `pc` names the next word.
/// A nonempty `slot` holds the branch PC and where to resume after this word.
pub struct Burst<'a> {
    pub gpr: &'a mut [u64; 32],
    pub fpr: &'a mut [u64; 32],
    pub hi: &'a mut u64,
    pub lo: &'a mut u64,
    pub fcsr: &'a mut u32,
    /// None leaves every COP0 word to the reference step.
    pub interrupts: Option<Interrupts<'a>>,
    pub cop1: bool,
    pub full_fpr: bool,
    /// The caller knows an earlier operation omitted the Inexact flag.
    pub inexact_missing: bool,
    pub pc: u64,
    pub slot: Option<(u64, u64)>,
    pub ram: &'a mut [u8],
    /// One value per halfword and one written bit per physical page.
    pub hidden: &'a mut [u8],
    pub written: &'a mut [u64],
    /// Return the mapping for the page containing a virtual byte address.
    /// None, misaligned bases and pages outside RAM all refuse access.
    pub fill: &'a mut dyn FnMut(u32) -> Option<Page>,
    /// True if an aligned physical doubleword is clear for a load or store.
    pub clear: &'a dyn Fn(u32, bool) -> bool,
    /// Instruction and data cache line records, indexed by virtual address.
    pub fetched: &'a mut [u32; 512],
    pub data: &'a mut [u32; 512],
    /// What RDRAM would hold of the data lines whose stores were not written
    /// back, and the top three bits of the addresses whose stores wait.
    pub unwritten: &'a mut [[u8; 16]; 512],
    pub cached_segment: u32,
    /// The lines that changed since the time that a running RSP has reached,
    /// what each held before, and how many entries.
    pub posted: &'a mut [u32; 128],
    pub posted_old: &'a mut [[u8; 16]; 128],
    pub posts: &'a mut u32,
    pub rsp_runs: bool,
    pub fill_cost: u32,
    pub data_fill_cost: u32,
    /// Time in instruction units. A fill, stall or final slot may pass zero.
    pub budget: u32,
    /// Retire at most one word. A branch leaves any live slot for next time.
    pub single: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Exit {
    Quantum,
    /// The word at PC requires the reference machine.
    Step,
    /// An unconditional idle loop with a no-op slot.
    Idle,
    /// Publish deferred output first, then retry at PC.
    Publish {
        physical: u32,
        store: bool,
    },
}

/// Work inside prepared CPU functions during this burst. A call can
/// return without retiring a word, for instance at a refused operation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Native {
    pub calls: u64,
    /// Part of `Report::retired` that ran in generated code.
    pub retired: u64,
    /// Part of the compiled count checked one word at a time.
    pub by_word: u64,
    /// On Exit::Step only, the next PC belongs to a matching part.
    /// The caller must still check if the reference step retires.
    pub step_inside: bool,
}

/// Counts for this request only. Retirements exclude fills and waits.
#[derive(Debug, Eq, PartialEq)]
pub struct Report {
    pub exit: Exit,
    pub left: i64,
    pub retired: u64,
    pub native: Native,
    pub fills: u64,
    pub data_fills: u64,
    pub stalls: u64,
    pub inexact_reads: u64,
    /// The banks of RDRAM, 1 MiB each, that held a COP0 word that ran here.
    pub stepped_banks: u8,
}

/// One machine's translations. No guest pointers survive a call.
pub struct Interpreter {
    bytes: u32,
    map: Box<[u32]>,
    /// Pages that the map holds, so that a guest that changes its TLB often
    /// does not clear all of it each time.
    filled: Vec<u32>,
    code_pages: Box<[u8]>,
    code_lines: Box<[u8]>,
    functions: Option<ffi::loader::Index>,
}

impl Interpreter {
    /// RAM must consist of whole pages and fit in the direct-mapped segment.
    pub fn new(bytes: usize) -> Self {
        assert!((PAGE..=0x2000_0000).contains(&bytes) && bytes.is_multiple_of(PAGE));
        ffi::check_layout();
        Self {
            bytes: bytes as u32,
            map: vec![UNFILLED; 1 << 20].into_boxed_slice(),
            filled: Vec::new(),
            code_pages: vec![0; bytes / PAGE].into_boxed_slice(),
            code_lines: vec![0; bytes / region::LINE].into_boxed_slice(),
            functions: None,
        }
    }

    /// Allow a fresh build on this machine. Each entry still checks the
    /// current mapping and all fixed bits. Sharing the build shares no guest
    /// state, translations or match results.
    pub fn with_functions(bytes: usize, code: std::sync::Arc<compile::Prepared>) -> Self {
        let mut cpu = Self::new(bytes);
        cpu.functions = Some(ffi::loader::Index::new(
            code,
            &mut cpu.code_pages,
            &mut cpu.code_lines,
        ));
        cpu
    }

    /// Would this reference step be inside a matching function part?
    /// Check before the step, including when the scheduler skipped a burst.
    /// `readable` must confirm direct RDRAM read access for each physical
    /// 4 KiB page, without publication. `translate` gives the physical
    /// address of a fetch through the TLB, if it hits. This grants no
    /// execution permission.
    pub fn covers_step(
        &self,
        pc: u64,
        ram: &[u8],
        translate: impl Fn(u32) -> Option<u32>,
        readable: impl Fn(usize) -> bool,
    ) -> bool {
        self.functions.as_ref().is_some_and(|code| {
            ram.len() == self.bytes as usize && code.covers_step(pc, ram, translate, readable)
        })
    }

    /// Forget cached translations, including refusals. Call after restoring
    /// state or changing address translations, permissions or deferred pages.
    pub fn invalidate(&mut self) {
        for page in self.filled.drain(..) {
            self.map[page as usize] = UNFILLED;
        }
    }

    /// Run live words, interpreting single steps, pending slots and misses.
    /// The callbacks must not panic or change mappings within a request.
    /// With prepared code, fill can be queried for any page of a candidate
    /// part. Only actual interpreter or data accesses can ask for publication.
    /// RAM and its side tables must describe the installation at construction.
    pub fn run(&mut self, burst: &mut Burst<'_>) -> Report {
        ffi::run(self, burst, None)
    }

    /// Run the same dispatch and write the first interpreted retirements
    /// as `[full PC, fetched word]`. The written length is the lesser of the
    /// output length and `report.retired - report.native.retired`. A buffer
    /// one longer than the budget also fits a final branch's delay slot.
    pub fn run_with_fallback(&mut self, burst: &mut Burst<'_>, output: &mut [[u64; 2]]) -> Report {
        ffi::run(self, burst, Some(output))
    }
}
