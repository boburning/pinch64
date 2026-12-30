// SPDX-License-Identifier: GPL-3.0-or-later

//! Index candidates, never match results. Stores stop generated code at
//! the next instruction. DMA, remapping and restore between requests need
//! no additional word cache invalidation.

use super::{Ctx, Entry, Prepared};
use crate::{NO_READ, PAGE, UNFILLED, region::LINE};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

const PHYSICAL: u32 = 0x1fff_ffff;
const NEXT: i32 = 4;
const QUANTUM: i32 = 1;

unsafe extern "C" {
    fn hybrid_piece(context: *mut Ctx, entry: Option<Entry>) -> i32;
}

pub(crate) struct Index {
    code: Arc<Prepared>,
    // (module, entry) pairs in plan order, including overlapping overlays.
    by_page: Vec<Vec<(usize, usize)>>,
    // Parts at mapped addresses, by the only virtual page of each.
    mapped: HashMap<u32, Vec<(usize, usize)>>,
}

impl Index {
    pub(crate) fn new(code: Arc<Prepared>, pages: &mut [u8], lines: &mut [u8]) -> Self {
        let mut by_page = vec![Vec::new(); pages.len()];
        let mut mapped: HashMap<_, Vec<_>> = HashMap::new();
        for (m, module) in code.modules.iter().enumerate() {
            for (i, (part, _)) in module.entries.iter().enumerate() {
                if part.mapped() {
                    mapped.entry(part.page()).or_default().push((m, i));
                    continue;
                }
                let span = part.physical();
                if span.end > pages.len() * PAGE {
                    continue;
                }
                for page in span.start / PAGE..span.end.div_ceil(PAGE) {
                    by_page[page].push((m, i));
                    pages[page] = 1;
                }
                lines[span.start / LINE..span.end.div_ceil(LINE)].fill(1);
            }
        }
        Self {
            code,
            by_page,
            mapped,
        }
    }

    // Share the address and overlay checks between entry and reporting.
    fn lookup(&self, pc: u64, mut accepts: impl FnMut(&super::Function) -> bool) -> Option<Entry> {
        let low = pc as u32;
        if pc != low as i32 as u64 || !low.is_multiple_of(4) {
            return None;
        }
        let parts = if matches!(low >> 29, 4 | 5) {
            self.by_page.get((low & PHYSICAL) as usize / PAGE)
        } else {
            self.mapped.get(&(low / PAGE as u32))
        };
        for &(m, i) in parts? {
            let (part, entry) = &self.code.modules[m].entries[i];
            if part.contains(low) && accepts(part) {
                return Some(*entry);
            }
        }
        None
    }

    // The reference step may run without a burst, or after devices have
    // changed RAM. Inspect the actual pre-step installation without using
    // or updating translations from the last burst.
    pub(crate) fn covers_step(
        &self,
        pc: u64,
        ram: &[u8],
        translate: impl Fn(u32) -> Option<u32>,
        readable: impl Fn(usize) -> bool,
    ) -> bool {
        self.lookup(pc, |part| {
            let span = if part.mapped() {
                match translate(pc as u32) {
                    Some(physical) if (physical as usize) < ram.len() => in_ram(part, physical),
                    _ => return false,
                }
            } else {
                part.physical()
            };
            (span.start / PAGE..span.end.div_ceil(PAGE)).all(&readable)
                && ram.get(span).is_some_and(|bytes| part.matches(bytes))
        })
        .is_some()
    }

    // SAFETY: c is a live with_context borrow for this installation.
    unsafe fn find(&self, c: &mut Ctx) -> Option<Entry> {
        self.lookup(c.pc, |part| {
            if part.mapped() {
                // SAFETY: As for this function.
                return unsafe { matches_mapped(c, part) };
            }
            let span = part.physical();
            // SAFETY: Only whole parts in installed RAM enter the index.
            // All their page numbers fit the private map. Do not lift a
            // deferred read or publish on a speculative fetch.
            if !unsafe { direct_pages(c, span.start / PAGE, span.end.div_ceil(PAGE)) } {
                return false;
            }
            // SAFETY: These bytes are in RAM. No call to C or callback
            // overlaps this borrow. Check the entire part on every entry.
            let live = unsafe { std::slice::from_raw_parts(c.ram.add(span.start), span.len()) };
            part.matches(live)
        })
    }

    // SAFETY: As for find. A pending slot can belong to a matching part
    // even though we never enter generated code to execute it alone.
    pub(in crate::ffi) unsafe fn covers(&self, c: &mut Ctx) -> bool {
        unsafe { self.find(c).is_some() }
    }

    // SAFETY: As for find. Keep the same context exclusively for this
    // burst and the same mappings until the next request.
    pub(in crate::ffi) unsafe fn run(&self, c: &mut Ctx) -> i32 {
        while c.left > 0 {
            let entry = if c.slot == 0 {
                // SAFETY: c is still live, including after each return from C.
                unsafe { self.find(c) }
            } else {
                None
            };
            // SAFETY: The index retains the library. Only a matching entry
            // can run. Its live reads are inside the checked pages, including
            // interlock peeks, which never cross a page boundary. The store
            // flags cover every physical line of the part, including aliases.
            let why = unsafe { hybrid_piece(c, entry) };
            if why != NEXT {
                return why;
            }
        }
        QUANTUM
    }
}

// SAFETY: first..end are installed physical page numbers. c owns the same
// map and callbacks as the C interpreter. A read grant alone is insufficient.
unsafe fn direct_pages(c: &mut Ctx, first: usize, end: usize) -> bool {
    // Physical aliases share code-store flags, but each grant belongs
    // to the virtual segment through which the CPU is fetching.
    let segment = c.pc as u32 & !PHYSICAL;
    for page in first..end {
        let va = segment + (page * PAGE) as u32;
        // SAFETY: As for this function.
        let entry = unsafe { translation(c, va) };
        if entry & (0xffff_f000 | NO_READ) != (page * PAGE) as u32 {
            return false;
        }
    }
    true
}

// SAFETY: c is a live with_context borrow.
unsafe fn translation(c: &mut Ctx, va: u32) -> u32 {
    // SAFETY: There are 2^20 entries, indexed by a 32-bit address.
    let entry = unsafe { &mut *c.map.add((va >> 12) as usize) };
    if *entry == UNFILLED {
        // SAFETY: fill has exclusive use of the callback object, disjoint
        // from the private map, until this synchronous call returns.
        *entry = unsafe { (c.fill)(c.fill_with, va) };
    }
    *entry
}

// Physical bytes of a part at a mapped address, given any address on its page.
fn in_ram(part: &super::Function, physical: u32) -> Range<usize> {
    let (page, span) = (physical as usize / PAGE * PAGE, part.in_page());
    page + span.start..page + span.end
}

// Which RAM holds the part is only known here. The generated code reads the
// same translation, which cannot change before it returns. Mark the lines
// first, so that a store to one of them through any address stops the code.
// Marks from an earlier translation remain. They only cost such a stop.
// SAFETY: As for find.
unsafe fn matches_mapped(c: &mut Ctx, part: &super::Function) -> bool {
    // SAFETY: As for this function.
    let entry = unsafe { translation(c, part.page() * PAGE as u32) };
    if entry & NO_READ != 0 {
        return false;
    }
    let span = in_ram(part, entry);
    // SAFETY: Page::entry only grants reads of pages wholly in RAM, and the
    // part ends with its page. No call to C or callback overlaps this borrow.
    let live = unsafe { std::slice::from_raw_parts(c.ram.add(span.start), span.len()) };
    if !part.matches(live) {
        return false;
    }
    // SAFETY: The flags cover all of RAM. The C code only reads them, and it
    // does not run now.
    unsafe {
        *c.code_pages.add(span.start / PAGE) = 1;
        for line in span.start / LINE..span.end.div_ceil(LINE) {
            *c.code_lines.add(line) = 1;
        }
    }
    true
}
