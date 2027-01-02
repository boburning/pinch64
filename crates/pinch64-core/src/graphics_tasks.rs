// SPDX-License-Identifier: GPL-3.0-or-later

//! Graphics tasks, recorded as the guest starts them, and a second RSP that
//! runs them again (feature `graphics-tasks`, #420).
//!
//! A host that draws pictures between those of the game needs the drawing
//! commands of a task once more, with other positions. [`Machine`] hands out
//! each task with memory as it was at the start, and [`GraphicsTaskRunner`]
//! runs it beside the guest, on any thread. An observer sees what each
//! transfer put into DMEM and may change it. What the bytes mean depends on
//! the microcode and is left to the observer.
//!
//! Recording is host observation. It changes no guest state, time or digest.

mod runner;
#[cfg(test)]
mod tests;

pub use runner::{GraphicsTaskRun, GraphicsTaskRunner, LoadedRow};

use crate::{
    dp::Dpc, hidden_rdram::WRITTEN_PAGE_BYTES, machine::Machine, rsp::Rsp, sp_dma::Landing,
    sp_memory::SpLocalMemory,
};
use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Mutex, Weak},
};

/// The OSTask header that libultra leaves in DMEM before it starts the RSP.
const TASK_TYPE: usize = 0xfc0;
const TASK_FLAGS: usize = 0xfc4;
const GRAPHICS: u32 = 1;
/// The task gave way earlier and goes on.
const RESUMED: u32 = 1;
/// SP_STATUS signal 1: the task gave way to another before its end.
const YIELDED: u8 = 1 << 1;

const LOAD_BLOCK: u32 = 0x33;
const LOAD_TILE: u32 = 0x34;
const LOAD_TLUT: u32 = 0x30;
const SET_TEXTURE_IMAGE: u32 = 0x3d;
const SET_COLOR_IMAGE: u32 = 0x3f;
/// An RDRAM address in those commands.
const IMAGE_ADDRESS: u32 = 0x00ff_ffff;
/// How far a color image is taken to reach: 320 by 240 pixels of 16 bits.
/// What the task drew itself is no texture that the guest changed.
const COLOR_IMAGE_BYTES: usize = 320 * 240 * 2;
/// A load that reaches further in RDRAM is taken for nonsense. TMEM holds
/// 4 KiB, but the rows of a tile can lie far apart.
const LONGEST_LOAD: usize = 1 << 18;

/// Copies of RDRAM kept at most. One is used again once the host has dropped
/// every task that reads it, so a prompt host needs two or three.
const COPIES: usize = 12;

/// Bytes at an offset into RDRAM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RdramBytes {
    pub offset: usize,
    pub bytes: Vec<u8>,
}

/// A graphics task as the guest started it.
pub struct GraphicsTask {
    rsp: Rsp,
    rdram: Arc<Vec<u8>>,
    /// The 4 KiB pages of RDRAM that may differ from the previous task's, 64
    /// to a word, or `None` if any may.
    pub written_pages: Option<Vec<u64>>,
    /// Whether the DPC took its commands from DMEM at the start.
    pub xbus: bool,
    /// The RDP's register state at the start, as
    /// [`RdpStateRecord::commands`](crate::RdpStateRecord::commands) gives it.
    pub rdp_state: Vec<[u32; 2]>,
    /// What a run finds in RDRAM in place of [`Self::rdram`], later entries
    /// over earlier ones.
    pub patches: Vec<RdramBytes>,
}

impl GraphicsTask {
    /// RDRAM at the start, without the patches.
    pub fn rdram(&self) -> &[u8] {
        &self.rdram
    }

    /// DMEM at the start, with the OSTask header in its last 64 bytes.
    pub fn dmem(&self) -> &[u8] {
        &self.rsp.local_memory().bytes()[..crate::sp_memory::BANK_BYTES]
    }
}

/// What the recorded machine did, in guest order.
pub enum GraphicsTaskEvent {
    /// A task starts. Another one still open never ends.
    Started(Box<GraphicsTask>),
    /// The RSP stopped and the latest task had not asked to go on. Some
    /// microcodes go on all the same. Then this comes again with all that
    /// was found since the start.
    Ended {
        /// What it loaded into DMEM that was not in RDRAM at its start, in
        /// order: a guest may still write a task's lists while it runs.
        /// Of a transfer with several rows, only the last one counts.
        loaded: Vec<RdramBytes>,
        /// Textures that were not in RDRAM at its start.
        textures: Vec<RdramBytes>,
    },
    /// The guest's state was replaced in the middle of the latest task.
    Abandoned,
}

/// The way from a device to the recorder. Every clone leads to the same one,
/// since an RSP that ran ahead is replaced by its copy. Only the machine keeps
/// the recorder.
#[derive(Clone, Default)]
pub(crate) struct Tap(Weak<Mutex<Recorder>>);

pub(crate) struct Recorder {
    sink: Box<dyn FnMut(GraphicsTaskEvent) + Send>,
    /// RDRAM at the start of the latest task.
    start: Option<Arc<Vec<u8>>>,
    /// The RSP runs that task, and not one in between.
    running: bool,
    /// The host knows that it ended.
    ended: bool,
    loaded: Vec<RdramBytes>,
    textures: Vec<RdramBytes>,
    /// The latest Set Texture Image.
    image: [u32; 2],
    /// What texture loads read since the last comparison.
    reads: Vec<Range<usize>>,
    color_images: Vec<u32>,
    copies: VecDeque<Kept>,
}

/// RDRAM as it was at a start, and the pages written since.
struct Kept {
    bytes: Arc<Vec<u8>>,
    stale: Vec<u64>,
}

impl Kept {
    fn new(ram: &[u8]) -> Self {
        Self {
            bytes: Arc::new(ram.to_vec()),
            stale: vec![0; ram.len().div_ceil(64 * WRITTEN_PAGE_BYTES)],
        }
    }

    /// Bring a copy that nobody reads up to date.
    fn refresh(&mut self, ram: &[u8]) {
        let bytes = Arc::get_mut(&mut self.bytes).expect("nobody else reads it");
        for (index, word) in self.stale.iter_mut().enumerate() {
            let mut bits = std::mem::take(word);
            while bits != 0 {
                let page = 64 * index + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let start = page * WRITTEN_PAGE_BYTES;
                let range = start..(start + WRITTEN_PAGE_BYTES).min(ram.len());
                bytes[range.clone()].copy_from_slice(&ram[range]);
            }
        }
    }
}

impl Recorder {
    fn new(sink: Box<dyn FnMut(GraphicsTaskEvent) + Send>) -> Self {
        Self {
            sink,
            start: None,
            running: false,
            ended: false,
            loaded: Vec::new(),
            textures: Vec::new(),
            image: [0; 2],
            reads: Vec::new(),
            color_images: Vec::new(),
            copies: VecDeque::new(),
        }
    }

    /// `pages` were written, or any page.
    fn written(&mut self, pages: Option<&[u64]>) {
        let Some(pages) = pages else {
            self.copies.clear();
            return;
        };
        for copy in &mut self.copies {
            for (stale, page) in copy.stale.iter_mut().zip(pages) {
                *stale |= page;
            }
        }
    }

    /// A completion wrote RAM `ranges`, which no record of written pages has.
    fn drawn(&mut self, ranges: &[Range<usize>]) {
        for range in ranges.iter().filter(|range| !range.is_empty()) {
            for page in range.start / WRITTEN_PAGE_BYTES..=(range.end - 1) / WRITTEN_PAGE_BYTES {
                for copy in &mut self.copies {
                    if let Some(word) = copy.stale.get_mut(page / 64) {
                        *word |= 1 << (page % 64);
                    }
                }
            }
        }
    }

    /// RDRAM as it is now, and the pages that may differ from the last copy.
    fn copy(&mut self, ram: &[u8]) -> (Arc<Vec<u8>>, Option<Vec<u64>>) {
        self.copies.retain(|copy| copy.bytes.len() == ram.len());
        let pages = self.copies.back().map(|copy| copy.stale.clone());
        let unread = |copy: &Kept| Arc::strong_count(&copy.bytes) == 1;
        let free = self.copies.iter().position(unread);
        let copy = match free.and_then(|index| self.copies.remove(index)) {
            Some(mut copy) => {
                copy.refresh(ram);
                copy
            }
            None => Kept::new(ram),
        };
        debug_assert!(copy.bytes[..] == *ram, "a write left no record");
        let bytes = copy.bytes.clone();
        self.copies.push_back(copy);
        if self.copies.len() > COPIES {
            self.copies.pop_front();
        }
        (bytes, pages)
    }

    fn started(&mut self, rsp: &Rsp, ram: &[u8], dp: Option<&Dpc>) {
        let dmem = rsp.local_memory().bytes();
        let word = |at: usize| u32::from_be_bytes(*dmem[at..].first_chunk().expect("in DMEM"));
        if word(TASK_TYPE) != GRAPHICS {
            self.running = false;
            return;
        }
        if word(TASK_FLAGS) & RESUMED != 0 {
            // The rest of a task is no use without its start.
            self.running = self.start.is_some();
            return;
        }
        // The copy of the last task may be free now.
        self.start = None;
        self.loaded.clear();
        self.textures.clear();
        self.reads.clear();
        self.color_images.clear();
        let (rdram, written_pages) = self.copy(ram);
        self.start = Some(rdram.clone());
        (self.running, self.ended) = (true, false);
        (self.sink)(GraphicsTaskEvent::Started(Box::new(GraphicsTask {
            rsp: rsp.unobserved(),
            rdram,
            written_pages,
            xbus: dp.is_some_and(Dpc::xbus),
            rdp_state: dp.map_or_else(Vec::new, Dpc::state_commands),
            patches: Vec::new(),
        })));
    }

    fn broke(&mut self, signals: u8) {
        if !std::mem::take(&mut self.running) || signals & YIELDED != 0 {
            return;
        }
        self.ended = true;
        (self.sink)(GraphicsTaskEvent::Ended {
            loaded: self.loaded.clone(),
            textures: self.textures.clone(),
        });
    }

    fn landed(&mut self, memory: &SpLocalMemory, landing: Landing) {
        let Some(start) = self.start.as_ref().filter(|_| self.running) else {
            return;
        };
        let offset = landing.address as usize;
        let range = offset..offset + landing.bytes;
        let bytes = &memory.bytes()[landing.dmem..landing.dmem + landing.bytes];
        let Some(before) = start.get(range.clone()) else {
            return;
        };
        // A patch also hides what was there at the start.
        let patched = |patch: &RdramBytes| {
            patch.offset < range.end && offset < patch.offset + patch.bytes.len()
        };
        if before != bytes || self.loaded.iter().any(patched) {
            self.loaded.push(RdramBytes {
                offset,
                bytes: bytes.to_vec(),
            });
        }
    }

    fn command(&mut self, opcode: u32, command: &[u32]) {
        let [high, low] = [command[0], command[1]];
        match opcode {
            SET_TEXTURE_IMAGE => self.image = [high, low & IMAGE_ADDRESS],
            _ if self.start.is_none() => {}
            SET_COLOR_IMAGE => {
                let image = low & IMAGE_ADDRESS;
                if !self.color_images.contains(&image) {
                    self.color_images.push(image);
                }
            }
            _ => {
                let size = self.image[0] >> 19 & 3;
                let width = (self.image[0] & 0x3ff) + 1;
                let bytes = |texels: u32| texels << size >> 1;
                let (s, t) = (high >> 12 & 0xfff, high & 0xfff);
                let (last_s, last_t) = (low >> 12 & 0xfff, low & 0xfff);
                let (from, to) = if opcode == LOAD_BLOCK {
                    (bytes(t * width + s), bytes(t * width + last_s + 1))
                } else {
                    // Coordinates with two bits of fraction.
                    (
                        bytes(t / 4 * width + s / 4),
                        bytes(last_t / 4 * width + last_s / 4 + 1),
                    )
                };
                // Loads read whole doublewords.
                let from = (self.image[1] + from) as usize;
                let to = (self.image[1] + to) as usize + 8;
                if from < to && to - from < LONGEST_LOAD {
                    self.reads.push(from..to);
                }
            }
        }
    }

    fn submitted(&mut self, ram: &[u8]) {
        let Some(start) = &self.start else {
            self.reads.clear();
            return;
        };
        for range in self.reads.drain(..) {
            let drawn = |&image: &u32| {
                let image = image as usize;
                image < range.end && range.start < image + COLOR_IMAGE_BYTES
            };
            let (Some(now), Some(before)) = (ram.get(range.clone()), start.get(range.clone()))
            else {
                continue;
            };
            if now == before || self.color_images.iter().any(drawn) {
                continue;
            }
            let known = self
                .textures
                .iter()
                .rev()
                .find(|patch| patch.offset == range.start && patch.bytes.len() == range.len());
            if known.is_none_or(|patch| patch.bytes != now) {
                self.textures.push(RdramBytes {
                    offset: range.start,
                    bytes: now.to_vec(),
                });
            }
        }
    }

    fn restored(&mut self) {
        self.copies.clear();
        self.running = false;
        if self.start.take().is_some() && !self.ended {
            (self.sink)(GraphicsTaskEvent::Abandoned);
        }
    }
}

impl Tap {
    fn tell(&self, event: impl FnOnce(&mut Recorder)) {
        if let Some(recorder) = self.0.upgrade() {
            event(&mut recorder.lock().expect("the host's sink did not panic"));
        }
    }

    /// The RSP ran BREAK with these SP_STATUS signals.
    pub(crate) fn broke(&self, signals: u8) {
        self.tell(|recorder| recorder.broke(signals));
    }

    /// An SP DMA has put its last row into DMEM.
    pub(crate) fn landed(&self, memory: &SpLocalMemory, landing: Landing) {
        self.tell(|recorder| recorder.landed(memory, landing));
    }

    /// The DPC took a whole command.
    pub(crate) fn command(&self, command: &[u32]) {
        let opcode = command[0] >> 24 & 0x3f;
        if matches!(
            opcode,
            LOAD_BLOCK | LOAD_TILE | LOAD_TLUT | SET_TEXTURE_IMAGE | SET_COLOR_IMAGE
        ) {
            self.tell(|recorder| recorder.command(opcode, command));
        }
    }

    /// The RSP handed commands to the DPC. What their loads read must be
    /// there by now.
    pub(crate) fn submitted(&self, ram: &[u8]) {
        self.tell(|recorder| recorder.submitted(ram));
    }
}

impl Machine {
    /// Hand every graphics task that starts from now on to `sink`, which runs
    /// on the thread that runs the machine. A task is one that the guest starts
    /// with libultra's OSTask header. At its start the machine copies the RDRAM
    /// written since an earlier one. This is host observation, no guest state:
    /// [`Self::restore`] keeps it and abandons the task in progress. A machine
    /// without an RSP records nothing.
    pub fn record_graphics_tasks(&mut self, sink: impl FnMut(GraphicsTaskEvent) + Send + 'static) {
        self.graphics_tasks = Some(Arc::new(Mutex::new(Recorder::new(Box::new(sink)))));
        self.attach_graphics_tasks();
    }

    /// Record no more, and drop the task in progress without an event.
    pub fn stop_recording_graphics_tasks(&mut self) {
        self.graphics_tasks = None;
    }

    fn attach_graphics_tasks(&mut self) {
        let tap = Tap(self
            .graphics_tasks
            .as_ref()
            .map_or_else(Weak::new, Arc::downgrade));
        if let Some(rsp) = &mut self.rsp {
            rsp.observe_tasks(tap.clone());
        }
        if let Some(dp) = &mut self.dp {
            dp.observe_tasks(tap);
        }
    }

    fn with_graphics_tasks(&self, event: impl FnOnce(&mut Recorder)) {
        if let Some(recorder) = &self.graphics_tasks {
            event(&mut recorder.lock().expect("the host's sink did not panic"));
        }
    }

    /// The guest's state was replaced.
    pub(crate) fn graphics_tasks_restored(&mut self) {
        self.with_graphics_tasks(Recorder::restored);
        self.attach_graphics_tasks();
    }

    /// A CPU write has taken the RSP out of HALT.
    #[cold]
    pub(crate) fn graphics_task_started(&self) {
        let Some(rsp) = &self.rsp else { return };
        self.with_graphics_tasks(|recorder| {
            recorder.written(
                self.hidden_rdram
                    .as_ref()
                    .and_then(|hidden| hidden.pending_pages()),
            );
            // The fast engine puts pages aside until its request ends.
            recorder.written(Some(self.yields.pages_aside()));
            recorder.started(rsp, &self.ram, self.dp.as_ref());
        });
    }

    /// The record of written pages is about to be cleared.
    pub(crate) fn graphics_tasks_note_written(&self) {
        self.with_graphics_tasks(|recorder| {
            recorder.written(
                self.hidden_rdram
                    .as_ref()
                    .and_then(|hidden| hidden.pending_pages()),
            );
        });
    }

    /// A completion is about to write RAM `ranges`.
    pub(crate) fn graphics_tasks_note_drawn(&self, ranges: &[Range<usize>]) {
        self.with_graphics_tasks(|recorder| recorder.drawn(ranges));
    }
}
