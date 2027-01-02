// SPDX-License-Identifier: GPL-3.0-or-later

//! Runs compiled functions within a burst. Their CACHE operations, floating
//! point and divisions are the interpreter's, and so are their memory accesses
//! but for those that [`Hits`] allows.

use super::{
    Burst, CHANGED, Compiled, DATA_LINES, Done, LINE, LINE_FILL, NO_READ, NO_WRITE, Refused,
    UNFILLED, UNWRITTEN, WRITE_BACK_IN_A_ROW, Word, page_of, require, sign,
};
use pinch64_native::cpu::{ANY_FLOAT, Code, Hits, Host, Layout, State, most_float_clocks};
use std::mem::offset_of;

/// Which lines a store outside cached KSEG0 reaches with nothing to post.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Posted {
    /// All, as the RSP does not run.
    Any,
    /// Only the one that was posted last.
    Last(Option<u32>),
}

/// What a burst needs to run compiled functions.
pub(in super::super) struct Use<'a> {
    compiled: Option<(&'a mut Compiled, &'a Code)>,
    /// Lines of the data cache that a load or store finds there, with nothing
    /// more to do. Each follows from the page map, the record of the line and
    /// the code in use, and goes before one of them changes.
    hits: &'a mut Hits,
    /// Which lines its stores outside cached KSEG0 may be in.
    posted: &'a mut Posted,
    /// The physical page of the function that runs, if it is a mapped one.
    page: u32,
    /// Time that is there beyond `left`, which then only stops blocks from
    /// beginning.
    kept: i64,
}

impl<'a> Use<'a> {
    pub fn new(
        compiled: Option<(&'a mut Compiled, &'a Code)>,
        hits: &'a mut Hits,
        posted: &'a mut Posted,
    ) -> Self {
        Self {
            compiled,
            hits,
            posted,
            page: 0,
            kept: 0,
        }
    }
}

macro_rules! offset {
    ($($field:tt)*) => {
        offset_of!(Burst<'static>, $($field)*)
    };
}

pub(in super::super) static LAYOUT: Layout = Layout {
    gpr: offset!(gpr),
    hi: offset!(hi),
    lo: offset!(lo),
    fcsr: offset!(fcsr),
    fetched: offset!(fetched),
    fpr: offset!(fpr),
    hits: offset!(compiled.hits),
    ram: offset!(ram),
    hidden: offset!(hidden),
    written: offset!(written),
    pc: offset!(pc),
    left: offset!(left),
    stalls: offset!(stalls),
    code_page: offset!(compiled.page),
    cop1: offset!(cop1),
    full_fpr: offset!(full_fpr),
    changed: offset!(rounds.changed),
};

impl Burst<'_> {
    /// Whether compiled code starts at PC.
    #[inline(always)]
    pub(super) fn has_compiled(&mut self, pc: u64) -> bool {
        self.fill_for_code(pc);
        match &mut self.compiled.compiled {
            Some((code, _)) => code.at(pc, self.ram, self.map).is_some(),
            None => false,
        }
    }

    /// The same where control has just gone, perhaps by a call. A place
    /// without compiled code counts it.
    #[inline(always)]
    pub(super) fn reaches_compiled(&mut self, pc: u64, called: bool) -> bool {
        self.fill_for_code(pc);
        match &mut self.compiled.compiled {
            Some((code, _)) => code.reached(pc, called, self.ram, self.map),
            None => false,
        }
    }

    /// Look up the page of a mapped PC.
    #[inline(always)]
    fn fill_for_code(&mut self, pc: u64) {
        if pc as u32 >> 30 != 2 {
            self.map_entry(pc);
        }
    }

    #[inline(always)]
    fn map_entry(&mut self, address: u64) -> u32 {
        let entry = self.map[page_of(address)];
        if entry & UNFILLED != 0 {
            self.fill_entry(address)
        } else {
            entry
        }
    }

    #[cold]
    #[inline(never)]
    fn fill_entry(&mut self, address: u64) -> u32 {
        let entry = (self.fill)(address as u32);
        self.map[page_of(address)] = entry;
        entry
    }

    /// The interpreter is about to store at a physical address.
    #[inline(always)]
    pub(super) fn leave_changed_code(&mut self, at: u32) {
        if let Some((code, _)) = &mut self.compiled.compiled {
            code.write(at);
        }
    }

    /// Run compiled code from PC. Returns where to go on, with all time taken
    /// from `left`.
    #[inline(never)]
    pub(super) fn run_compiled(&mut self, pc: u64) -> u64 {
        // So close to the time to keep a state, compiled code hardly ever
        // reaches it, as it takes the time of a whole block first.
        const NEAR: i64 = 200;
        // Compiled code that stops this soon after the burst began often waits
        // for a device. The burst then ends before it could pass any round, so
        // its state is not worth keeping.
        const SOON: i64 = 32;
        self.pc = pc;
        while self.left > 0 {
            let before = self.left;
            // Come back in time to look for a round that repeats.
            let due = self.rounds.due.max(0);
            self.compiled.kept = if due < before { due } else { 0 };
            self.left -= self.compiled.kept;
            let lost = self.run_functions();
            self.left += self.compiled.kept;
            if lost {
                self.reaches_compiled(self.pc, false);
            }
            if self.left == before {
                break;
            }
            if self.left > 0 && (self.pc == self.rounds.pc || self.left <= self.rounds.due) {
                self.left -= self.pass_rounds(self.pc, 0);
            } else if self.left > 0
                && due > 0
                && self.left - due <= NEAR
                && self.rounds.start - self.left >= SOON
            {
                // Do it now, rather than interpret up to that time.
                self.rounds.due = self.left;
                self.left -= self.pass_rounds(self.pc, 0);
            } else {
                break;
            }
        }
        self.pc
    }

    /// Returns whether it stopped where no compiled code starts.
    fn run_functions(&mut self) -> bool {
        let before = self.completed();
        let lost = loop {
            self.fill_for_code(self.pc);
            let Some((index, code)) = &mut self.compiled.compiled else {
                break false;
            };
            let code = *code;
            let Some((function, page)) = index.at(self.pc, self.ram, self.map) else {
                break true;
            };
            self.compiled.page = page;
            if index.takes_lines() {
                self.compiled.hits.clear_stores();
            }
            self.follow_posts();
            #[cfg(debug_assertions)]
            self.check_hits();
            let goes_on = code.run(function as usize, self);
            if !goes_on || self.left <= 0 || self.pc == self.rounds.pc {
                break false;
            }
        };
        let count = self.completed().wrapping_sub(before);
        if let Some((code, _)) = &mut self.compiled.compiled {
            code.stats.instructions += count;
        }
        lost
    }

    /// Instructions completed, up to a constant.
    fn completed(&self) -> u64 {
        let fills = (self.fills + self.data_fills).wrapping_mul(LINE_FILL.into());
        0_u64
            .wrapping_sub(self.left.cast_unsigned())
            .wrapping_sub(fills)
            .wrapping_sub(self.stalls)
    }

    /// Where an access of compiled code goes, if it can complete in the time
    /// left without anything unusual.
    #[inline(always)]
    fn reachable(&mut self, address: u64, bytes: u64, refuse: u32) -> Result<u32, Refused> {
        require(address & (bytes - 1) == 0 && sign(address as u32) == address)?;
        let entry = self.map_entry(address);
        require(entry & refuse == 0)?;
        let at = entry & !0xfff | address as u32 & 0xfff;
        let held = self.data[(address >> 4) as usize % DATA_LINES] & LINE;
        require(held == (at >> 4) + 1 || self.left + self.compiled.kept >= i64::from(LINE_FILL))?;
        Ok(at)
    }

    #[inline(always)]
    fn load_compiled<const N: usize>(&mut self, address: u64) -> Result<[u8; N], Refused> {
        let at = self.reachable(address, N as u64, NO_READ)?;
        Ok(self.load_from(address, at))
    }

    /// Where to put the data of a store, which must complete.
    #[inline(always)]
    fn store_compiled(&mut self, address: u64, bytes: u64) -> Result<u32, Refused> {
        let at = self.storable(address, bytes)?;
        self.prepare_store(address, at)?;
        Ok(at)
    }

    #[inline(always)]
    fn storable(&mut self, address: u64, bytes: u64) -> Result<u32, Refused> {
        let at = self.reachable(address, bytes, NO_WRITE)?;
        // The running function may be what it changes.
        let code = self.compiled.compiled.as_ref();
        require(!code.is_some_and(|(code, _)| code.holds(at)))?;
        Ok(at)
    }

    #[inline(always)]
    fn access_compiled(&mut self, opcode: u32, address: u64, value: u64) -> Done {
        let register = value as usize & 31;
        match opcode {
            0x20 => {
                let [value] = self.load_compiled(address)?;
                self.set(register, value as i8 as u64);
            }
            0x21 => {
                let value = i16::from_be_bytes(self.load_compiled(address)?);
                self.set(register, value as u64);
            }
            0x23 => {
                let value = i32::from_be_bytes(self.load_compiled(address)?);
                self.set(register, value as u64);
            }
            0x24 => {
                let [value] = self.load_compiled(address)?;
                self.set(register, value.into());
            }
            0x25 => {
                let value = u16::from_be_bytes(self.load_compiled(address)?);
                self.set(register, value.into());
            }
            0x27 => {
                let value = u32::from_be_bytes(self.load_compiled(address)?);
                self.set(register, value.into());
            }
            0x37 => {
                let value = u64::from_be_bytes(self.load_compiled(address)?);
                self.set(register, value);
            }
            0x22 | 0x26 => {
                self.reachable(address, 1, NO_READ)?;
                let word = Word(value as u32);
                return self.load_part(word, self.b(word));
            }
            0x2a | 0x2e => {
                self.storable(address, 1)?;
                return self.store_part(Word(value as u32), opcode == 0x2a);
            }
            0x28 => {
                let at = self.store_compiled(address, 1)?;
                self.store_byte(at, value as u8);
            }
            0x29 => {
                let at = self.store_compiled(address, 2)?;
                self.put_halfword(at, value as u16);
            }
            0x2b => {
                let at = self.store_compiled(address, 4)?;
                self.put_word(at, value as u32);
            }
            0x3f => {
                let at = self.store_compiled(address, 8)?;
                self.put_doubleword(at, value);
            }
            0x31 => {
                require(self.cop1)?;
                let value = u32::from_be_bytes(self.load_compiled(address)?);
                self.set_single(register, value);
            }
            0x35 => {
                require(self.cop1)?;
                let value = u64::from_be_bytes(self.load_compiled(address)?);
                self.fpr[self.double(register)] = value;
            }
            0x39 => {
                require(self.cop1)?;
                let at = self.store_compiled(address, 4)?;
                self.put_word(at, self.single(register));
            }
            0x3d => {
                require(self.cop1)?;
                let at = self.store_compiled(address, 8)?;
                self.put_doubleword(at, self.fpr[self.double(register)]);
            }
            _ => return Err(Refused),
        }
        Ok(())
    }

    /// An access at this address completed. Let the next ones to its line do so
    /// without a call, if the line is in RDRAM and no device waits for it. Only
    /// a store lets more stores do so.
    #[inline(always)]
    fn allow(&mut self, address: u64, store: bool) {
        let low = address as u32;
        let entry = self.map[page_of(address)];
        let at = entry & !0xfff | low & 0xfff;
        let record = self.data[low as usize >> 4 & (DATA_LINES - 1)];
        if entry & NO_READ == 0 && record & LINE == (at >> 4) + 1 {
            self.compiled
                .hits
                .allow(low, at, store && self.allows_stores(low));
        }
    }

    /// Whether a store to a line that is a hit has nothing to do but write.
    /// That takes a line that is changed already. Through cached KSEG0 its old
    /// bytes must be kept for SP DMA. Elsewhere none may be, and with the RSP
    /// running the line must be the one that was posted last.
    #[inline(always)]
    fn allows_stores(&self, address: u32) -> bool {
        let entry = self.map[page_of(address.into())];
        let at = entry & !0xfff | address & 0xfff;
        let record = self.data[address as usize >> 4 & (DATA_LINES - 1)];
        let code = self.compiled.compiled.as_ref();
        let line = at >> 4;
        let shown = || {
            let kept = self.data[line as usize % DATA_LINES];
            kept & !CHANGED != (line + 1) | UNWRITTEN
                && match self.posted() {
                    Posted::Any => true,
                    Posted::Last(last) => last == Some(line),
                }
        };
        entry & NO_WRITE == 0
            && record & CHANGED != 0
            && if address >> 29 == self.cached_segment {
                record & UNWRITTEN != 0
            } else {
                shown()
            }
            && !code.is_some_and(|(code, _)| code.holds(at))
    }

    #[inline(always)]
    fn posted(&self) -> Posted {
        if self.rsp_runs {
            let last = (*self.posts as usize).checked_sub(1);
            Posted::Last(last.map(|last| self.posted[last]))
        } else {
            Posted::Any
        }
    }

    /// Take back the stores that [`Self::posted`] no longer allows.
    #[inline(always)]
    pub(super) fn follow_posts(&mut self) {
        let posted = self.posted();
        let before = std::mem::replace(self.compiled.posted, posted);
        if posted != before && posted != Posted::Any {
            match before {
                Posted::Any => self.compiled.hits.clear_stores(),
                Posted::Last(Some(line)) => self.forget_stores(line),
                Posted::Last(None) => {}
            }
        }
    }

    /// Take back stores to a physical line, whatever its address. The index
    /// has one bit more than addresses within a page share.
    #[inline(always)]
    pub(super) fn forget_stores(&mut self, line: u32) {
        for line in [line, line ^ (DATA_LINES as u32 / 2)] {
            self.compiled.hits.forget_stores(line as usize % DATA_LINES);
        }
    }

    /// The record at this index changes.
    #[inline(always)]
    pub(super) fn forget_hit(&mut self, index: usize) {
        self.compiled.hits.forget(index);
    }

    /// Panics if something changed what a hit follows from.
    #[cfg(debug_assertions)]
    fn check_hits(&self) {
        for (line, physical, stores) in self.compiled.hits.iter() {
            let entry = self.map[page_of(line.into())];
            let record = self.data[line as usize >> 4 & (DATA_LINES - 1)];
            assert!(
                entry & NO_READ == 0
                    && entry & !0xfff | line & 0xfff == physical
                    && record & LINE == (physical >> 4) + 1
                    && (!stores || self.allows_stores(line)),
                "the hit at {line:08x} is out of date"
            );
        }
    }

    /// `FORMAT` and `FUNCTION` as for [`Host::float`].
    #[inline(always)]
    fn float_compiled<const FORMAT: u32, const FUNCTION: u32>(
        &mut self,
        word: Word,
        pc: u32,
    ) -> Done {
        // The same word, with bits that the compiler knows.
        let named = match FORMAT {
            ANY_FLOAT => word,
            0..16 => Word(word.0 & !(31 << 21) | FORMAT << 21),
            _ if FUNCTION == 0x30 => Word(word.0 & !(31 << 21) | FORMAT << 21 | 0x30),
            _ => Word(word.0 & !(31 << 21 | 63) | FORMAT << 21 | FUNCTION),
        };
        debug_assert_eq!(named.0, word.0);
        let word = named;
        require(self.cop1)?;
        match word.rs() {
            0..8 => return self.move_float(word, self.b(word)),
            _ if self.other_mode && super::computes(word.0) => return self.mode_compiled(word, pc),
            16 if word.0 & 63 < 4 => self.single_operation(word)?,
            _ if FORMAT == ANY_FLOAT => self.other_operation(word)?,
            _ => self.other_operation_here(word)?,
        }
        self.left += i64::from(most_float_clocks(word.0));
        Ok(())
    }

    /// An exact step's fetch fills no line, but this code then does.
    #[inline(never)]
    fn mode_compiled(&mut self, word: Word, pc: u32) -> Done {
        // Bit 0 marks a delay slot, after which the next word is elsewhere.
        require(pc & 1 == 0)?;
        let at = self.code_at(pc);
        require(self.fetched[pc as usize >> 5 & (self.fetched.len() - 1)] == (at >> 5) + 1)?;
        // A wait for the word before is not among the clocks already taken.
        require(self.left + self.compiled.kept > 0)?;
        self.compute_in_mode(word, sign(pc), at)?;
        self.left += i64::from(most_float_clocks(word.0));
        self.stepped(sign(pc), at);
        Ok(())
    }

    fn status_compiled(&mut self, word: Word, pc: u32) -> Done {
        if word.rs() == 0 {
            self.set(word.rt(), sign(self.status));
        } else {
            let (left, stalls) = (self.left, self.stalls);
            self.write_status(self.b(word))?;
            (self.left, self.stalls) = (left, stalls);
        }
        self.stepped(pc.into(), self.code_at(pc));
        Ok(())
    }

    fn cache_compiled(&mut self, address: u64, operation: u32) -> Done {
        require(address & 3 == 0 && sign(address as u32) == address)?;
        // No operation takes longer. The words after it already took theirs.
        require(self.left + self.compiled.kept >= i64::from(WRITE_BACK_IN_A_ROW))?;
        let entry = self.map_entry(address);
        require(entry & NO_READ == 0)?;
        self.cache_line(
            operation as usize,
            address,
            entry & !0xfff | address as u32 & 0xfff,
        )
    }

    /// The physical address of a word of the running function.
    fn code_at(&self, pc: u32) -> u32 {
        if pc >> 30 == 2 {
            pc & 0x1fff_ffff
        } else {
            self.compiled.page | pc & 0xfff
        }
    }
}

impl<'a> Host<'a> for Burst<'a> {
    const LAYOUT: &'static Layout = &LAYOUT;

    #[inline(always)]
    fn state(&mut self) -> State<'_, 'a> {
        State {
            gpr: &mut self.gpr,
            hi: &mut self.hi,
            lo: &mut self.lo,
            fcsr: &mut self.fcsr,
            fetched: &mut self.fetched,
            fpr: &mut self.fpr,
            hits: &mut self.compiled.hits,
            ram: &mut self.ram,
            hidden: &mut self.hidden,
            written: &mut self.written,
            pc: &mut self.pc,
            left: &mut self.left,
            stalls: &mut self.stalls,
            code_page: &mut self.compiled.page,
            cop1: &mut self.cop1,
            full_fpr: &mut self.full_fpr,
            changed: &mut self.rounds.changed,
        }
    }

    #[inline(always)]
    fn access<const OPCODE: u32>(&mut self, address: u64, value: u64) -> bool {
        let done = self.access_compiled(OPCODE, address, value).is_ok();
        if done {
            self.allow(address, OPCODE & 8 != 0);
        }
        done
    }

    fn line(&mut self, pc: u32) -> bool {
        self.fetched(sign(pc), self.code_at(pc));
        self.left + self.compiled.kept >= 0
    }

    fn float<const FORMAT: u32, const FUNCTION: u32>(&mut self, word: u32, pc: u32) -> bool {
        self.float_compiled::<FORMAT, FUNCTION>(Word(word), pc)
            .is_ok()
    }

    fn divide(&mut self, word: u32) -> bool {
        let (word, left, stalls) = (Word(word), self.left, self.stalls);
        let done = self.multiply_or_divide(word, self.a(word), self.b(word));
        (self.left, self.stalls) = (left, stalls);
        done.is_ok()
    }

    fn status(&mut self, word: u32, pc: u32) -> bool {
        self.status_compiled(Word(word), pc).is_ok()
    }

    fn cache(&mut self, address: u64, operation: u32) -> bool {
        self.cache_compiled(address, operation).is_ok()
    }
}
