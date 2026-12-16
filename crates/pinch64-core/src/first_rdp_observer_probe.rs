// SPDX-License-Identifier: GPL-3.0-or-later
//! Disposable, single-threaded reference-cartridge attribution.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;
use std::panic::Location;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Barrier {
    BackingRead,
    BackingWrite,
    DpcAccess,
    NextSubmission,
    RendererCompletion,
    SyncFull,
    RiWrite,
    Vi,
    HostReturn,
}

#[derive(Clone, Copy)]
pub enum EndObservation {
    Strict,
    XbusWithoutOutput,
    CheckBackingReads,
    CheckBackingReadsAndStatus,
    CheckBackingReadsAndDpcReads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DrawScope {
    RspDraw,
    CpuOrNonIdentity,
    LoadOnly,
    LoadAndDraw,
    SyncFull,
    EmptyFootprint,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SyncUpload {
    pub fallback: bool,
    pub rdram: usize,
    pub hidden: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum UploadKind {
    None,
    Rdram,
    Hidden,
    Both,
    Fallback,
}

impl SyncUpload {
    fn kind(self) -> UploadKind {
        match (self.fallback, self.rdram != 0, self.hidden != 0) {
            (true, _, _) => UploadKind::Fallback,
            (false, false, false) => UploadKind::None,
            (false, true, false) => UploadKind::Rdram,
            (false, false, true) => UploadKind::Hidden,
            (false, true, true) => UploadKind::Both,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BatchStop {
    Observer(Barrier),
    Successor(DrawScope),
    Upload(UploadKind),
    NoSuccessor,
}

#[derive(Default)]
struct Batches {
    size: usize,
    finished: BTreeMap<usize, usize>,
    stops: BTreeMap<BatchStop, usize>,
    next_submissions: BTreeMap<(DrawScope, UploadKind), usize>,
    rdram_bytes: usize,
    hidden_bytes: usize,
    edges_after_hidden_repair: usize,
    last_hidden_repair: bool,
}

impl Batches {
    fn end(&mut self, reason: BatchStop) {
        if self.size != 0 {
            *self
                .finished
                .entry(std::mem::take(&mut self.size))
                .or_default() += 1;
            *self.stops.entry(reason).or_default() += 1;
        }
    }

    fn visit(
        &mut self,
        draw: DrawScope,
        barrier: Option<Barrier>,
        upload: SyncUpload,
        hidden_repair: bool,
    ) {
        if self.size != 0 {
            let reason = match barrier {
                Some(Barrier::NextSubmission) => {
                    let kind = upload.kind();
                    *self.next_submissions.entry((draw, kind)).or_default() += 1;
                    self.rdram_bytes += upload.rdram;
                    self.hidden_bytes += upload.hidden;
                    if draw != DrawScope::RspDraw {
                        BatchStop::Successor(draw)
                    } else if kind == UploadKind::None {
                        self.edges_after_hidden_repair += usize::from(self.last_hidden_repair);
                        self.last_hidden_repair = hidden_repair;
                        self.size += 1;
                        return;
                    } else {
                        BatchStop::Upload(kind)
                    }
                }
                Some(other) => BatchStop::Observer(other),
                None => BatchStop::NoSuccessor,
            };
            self.end(reason);
        }
        if draw == DrawScope::RspDraw {
            self.size = 1;
            self.last_hidden_repair = hidden_repair;
        }
    }
}

struct Window {
    start: u64,
    ranges: Vec<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub barrier: Barrier,
    pub ticks: u64,
    pub site: Option<&'static Location<'static>>,
    pub dpc: Option<(&'static str, u32)>,
}

#[derive(Default)]
pub struct Probe {
    pub completions: usize,
    pub passed_rsp_xbus_end: usize,
    pub passed_rsp_rdram_end: usize,
    pub passed_status_reads: usize,
    pub passed_dpc_reads: [usize; 8],
    pub candidates: usize,
    pub samples: Vec<Sample>,
    window: Option<Window>,
    batches: Batches,
}

thread_local! {
    static END_OBSERVATION: Cell<EndObservation> = const { Cell::new(EndObservation::Strict) };
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static TICK: Cell<u64> = const { Cell::new(0) };
    static PROBE: RefCell<Probe> = RefCell::new(Probe::default());
}

pub fn begin(end_observation: EndObservation) {
    END_OBSERVATION.set(end_observation);
    RECORDING.set(true);
    PROBE.set(Probe::default());
    ACTIVE.set(false);
}

pub fn enabled() -> bool {
    RECORDING.get()
}

pub fn take() -> Probe {
    stop(Barrier::HostReturn, TICK.get());
    RECORDING.set(false);
    let mut probe = PROBE.take();
    let reason = match probe.samples.last().map(|sample| sample.barrier) {
        Some(barrier) if barrier != Barrier::NextSubmission => BatchStop::Observer(barrier),
        _ => BatchStop::NoSuccessor,
    };
    probe.batches.end(reason);
    probe
}

#[inline(always)]
pub(crate) fn time(ticks: u64) {
    if ACTIVE.get() {
        TICK.set(ticks);
    }
}

pub fn completion(
    mut draw: DrawScope,
    targets: &[Range<usize>],
    ticks: u64,
    upload: SyncUpload,
    hidden_repair: bool,
) {
    if !enabled() {
        return;
    }
    if draw == DrawScope::RspDraw && targets.is_empty() {
        draw = DrawScope::EmptyFootprint;
    }
    stop(Barrier::RendererCompletion, ticks);
    PROBE.with_borrow_mut(|probe| {
        probe.completions += 1;
        probe.batches.visit(
            draw,
            probe.samples.last().map(|sample| sample.barrier),
            upload,
            hidden_repair,
        );
        if draw == DrawScope::RspDraw {
            probe.candidates += 1;
            probe.window = Some(Window {
                start: ticks,
                // The RDP also writes hidden values shared by both bytes of a halfword.
                ranges: targets
                    .iter()
                    .map(|range| (range.start & !1)..range.end.next_multiple_of(2))
                    .collect(),
            });
            TICK.set(ticks);
            ACTIVE.set(true);
        }
    });
}

fn finish(
    probe: &mut Probe,
    barrier: Barrier,
    ticks: u64,
    site: Option<&'static Location<'static>>,
) {
    let window = probe.window.take().expect("active window");
    probe.samples.push(Sample {
        barrier,
        ticks: ticks - window.start,
        site,
        dpc: None,
    });
    ACTIVE.set(false);
}

pub fn stop(barrier: Barrier, ticks: u64) -> bool {
    if !ACTIVE.get() {
        return false;
    }
    PROBE.with_borrow_mut(|probe| finish(probe, barrier, ticks, None));
    true
}

pub(crate) fn inspect_rsp_end(xbus: bool) -> bool {
    ACTIVE.get()
        && match END_OBSERVATION.get() {
            EndObservation::Strict => false,
            EndObservation::XbusWithoutOutput => xbus,
            EndObservation::CheckBackingReads
            | EndObservation::CheckBackingReadsAndStatus
            | EndObservation::CheckBackingReadsAndDpcReads => true,
        }
}

pub(crate) fn record_passed_rsp_end(xbus: bool) {
    if ACTIVE.get() {
        PROBE.with_borrow_mut(|probe| {
            if xbus {
                probe.passed_rsp_xbus_end += 1;
            } else {
                probe.passed_rsp_rdram_end += 1;
            }
        });
    }
}

pub(crate) fn stop_dpc(operation: &'static str, register: u32, ticks: u64) -> bool {
    if ACTIVE.get() && operation == "read" && register < 0x20 && register.is_multiple_of(4) {
        let pass = match END_OBSERVATION.get() {
            EndObservation::CheckBackingReadsAndStatus => register == 0x0c,
            EndObservation::CheckBackingReadsAndDpcReads => true,
            _ => false,
        };
        if pass {
            // These registers observe the modeled cursor, pipe flags and
            // guest counters. Publishing a draw only changes memory, TMEM,
            // and its output stage.
            PROBE.with_borrow_mut(|probe| {
                probe.passed_dpc_reads[(register / 4) as usize] += 1;
                if register == 0x0c {
                    probe.passed_status_reads += 1;
                }
            });
            return false;
        }
    }
    if !stop(Barrier::DpcAccess, ticks) {
        return false;
    }
    PROBE.with_borrow_mut(|probe| {
        probe
            .samples
            .last_mut()
            .expect("DPC ended an active window")
            .dpc = Some((operation, register));
    });
    true
}

pub(crate) fn stop_current_ri() {
    if ACTIVE.get() {
        stop(Barrier::RiWrite, TICK.get());
    }
}

pub(crate) fn retag_dpc(barrier: Barrier) {
    PROBE.with_borrow_mut(|probe| {
        let sample = probe
            .samples
            .last_mut()
            .expect("DPC ended an active window");
        assert_eq!(sample.barrier, Barrier::DpcAccess);
        sample.barrier = barrier;
    });
}

#[inline(always)]
pub(crate) fn observe(range: &Range<usize>, barrier: Barrier, caller: &'static Location<'static>) {
    if !ACTIVE.get() || range.is_empty() {
        return;
    }
    PROBE.with_borrow_mut(|probe| {
        let window = probe.window.as_ref().expect("active window");
        if window
            .ranges
            .iter()
            .any(|pending| range.start < pending.end && pending.start < range.end)
        {
            finish(probe, barrier, TICK.get(), Some(caller));
        }
    });
}

pub fn report() {
    let mut probe = take();
    eprintln!(
        "rdp_first_observer completions={} eligible={} observed={} passed_rsp_xbus_end={} passed_rsp_rdram_end={} passed_status_reads={}",
        probe.completions,
        probe.candidates,
        probe.samples.len(),
        probe.passed_rsp_xbus_end,
        probe.passed_rsp_rdram_end,
        probe.passed_status_reads,
    );
    eprintln!(
        "rdp_first_observer passed_dpc_reads={:?}",
        probe.passed_dpc_reads
    );
    let batches = &probe.batches;
    let batch_count = batches.finished.values().sum::<usize>();
    assert_eq!(
        batches
            .finished
            .iter()
            .map(|(size, count)| size * count)
            .sum::<usize>(),
        probe.candidates,
    );
    eprintln!(
        "rdp_strict_batch batches={batch_count} eligible={} potential_waits_removed={} potential_remaining_completions={} sizes={:?}",
        probe.candidates,
        probe.candidates - batch_count,
        probe.completions - probe.candidates + batch_count,
        batches.finished,
    );
    eprintln!(
        "rdp_strict_batch stops={:?} next_submissions={:?} next_uploaded_rdram_bytes={} next_uploaded_hidden_values={} edges_after_hidden_repair={}",
        batches.stops,
        batches.next_submissions,
        batches.rdram_bytes,
        batches.hidden_bytes,
        batches.edges_after_hidden_repair,
    );
    probe.samples.sort_by_key(|sample| sample.ticks);
    let samples = &probe.samples;
    for (label, barrier) in [
        ("all", None),
        ("backing_read", Some(Barrier::BackingRead)),
        ("backing_write", Some(Barrier::BackingWrite)),
        ("dpc_access", Some(Barrier::DpcAccess)),
        ("next_submission", Some(Barrier::NextSubmission)),
        ("renderer_completion", Some(Barrier::RendererCompletion)),
        ("sync_full", Some(Barrier::SyncFull)),
        ("ri_write", Some(Barrier::RiWrite)),
        ("vi", Some(Barrier::Vi)),
        ("host_return", Some(Barrier::HostReturn)),
    ] {
        let selected: Vec<_> = samples
            .iter()
            .filter(|sample| barrier.is_none() || Some(sample.barrier) == barrier)
            .collect();
        let count = selected.len();
        if count == 0 {
            continue;
        }
        let rank = |percent: usize| selected[(percent * count).div_ceil(100) - 1].ticks;
        let zero = selected
            .iter()
            .take_while(|sample| sample.ticks == 0)
            .count();
        let cycles = selected.iter().map(|sample| sample.ticks).sum::<u64>();
        let mut sites = std::collections::BTreeMap::new();
        let mut dpc = std::collections::BTreeMap::new();
        for site in selected.iter().filter_map(|sample| sample.site) {
            *sites.entry(site.to_string()).or_insert(0usize) += 1;
        }
        for (operation, register) in selected.iter().filter_map(|sample| sample.dpc) {
            *dpc.entry(format!("{operation}_{register:#04x}"))
                .or_insert(0usize) += 1;
        }
        eprintln!(
            "rdp_first_observer barrier={label} count={count} zero={zero} ticks_sum={cycles} p50={} p95={} max={} sites={sites:?} dpc={dpc:?}",
            rank(50),
            rank(95),
            selected[count - 1].ticks,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sibling_byte_write_shares_the_hidden_halfword() {
        begin(EndObservation::Strict);
        let target = 3..4;
        completion(
            DrawScope::RspDraw,
            std::slice::from_ref(&target),
            10,
            SyncUpload::default(),
            false,
        );
        time(13);
        observe(&(1..2), Barrier::BackingWrite, Location::caller());
        time(17);
        observe(&(2..3), Barrier::BackingWrite, Location::caller());
        assert!(!stop(Barrier::HostReturn, 99));
        let trace = take();
        assert_eq!(trace.candidates, 1);
        assert_eq!(trace.samples.len(), 1);
        assert_eq!(trace.samples[0].barrier, Barrier::BackingWrite);
        assert_eq!(trace.samples[0].ticks, 7);
    }

    #[test]
    fn modeled_status_does_not_hide_the_next_dpc_barrier() {
        begin(EndObservation::CheckBackingReadsAndStatus);
        let target = 2..4;
        completion(
            DrawScope::RspDraw,
            std::slice::from_ref(&target),
            10,
            SyncUpload::default(),
            false,
        );
        assert!(!stop_dpc("read", 0x0c, 13));
        assert!(!stop_dpc("read", 0x0c, 15));
        assert!(stop_dpc("read", 0x08, 17));
        let trace = take();
        assert_eq!(trace.passed_status_reads, 2);
        assert_eq!(trace.samples.len(), 1);
        assert_eq!(trace.samples[0].ticks, 7);
        assert_eq!(trace.samples[0].dpc, Some(("read", 0x08)));
    }

    #[test]
    fn modeled_dpc_reads_do_not_hide_the_next_write_barrier() {
        begin(EndObservation::CheckBackingReadsAndDpcReads);
        let target = 2..4;
        completion(
            DrawScope::RspDraw,
            std::slice::from_ref(&target),
            10,
            SyncUpload::default(),
            false,
        );
        assert!(!stop_dpc("read", 0x0c, 13));
        assert!(!stop_dpc("read", 0x08, 15));
        assert!(stop_dpc("rsp_write", 0x00, 17));
        let trace = take();
        assert_eq!(trace.passed_dpc_reads, [0, 0, 1, 1, 0, 0, 0, 0]);
        assert_eq!(trace.passed_status_reads, 1);
        assert_eq!(trace.samples.len(), 1);
        assert_eq!(trace.samples[0].dpc, Some(("rsp_write", 0x00)));
    }

    #[test]
    fn consecutive_draws_join_only_across_an_unchanged_renderer_sync() {
        let mut batches = Batches::default();
        let no_upload = SyncUpload::default();
        let both = SyncUpload {
            rdram: 4,
            hidden: 2,
            fallback: false,
        };
        let fallback = SyncUpload {
            fallback: true,
            ..no_upload
        };
        let next_draw = Some(Barrier::NextSubmission);

        batches.visit(DrawScope::RspDraw, None, fallback, false);
        batches.visit(DrawScope::RspDraw, next_draw, no_upload, false);
        batches.visit(DrawScope::RspDraw, next_draw, both, false);
        batches.visit(DrawScope::RspDraw, next_draw, fallback, false);
        batches.visit(
            DrawScope::RspDraw,
            Some(Barrier::SyncFull),
            no_upload,
            false,
        );
        batches.visit(DrawScope::LoadOnly, next_draw, no_upload, false);

        assert_eq!(batches.finished, BTreeMap::from([(1, 3), (2, 1)]));
        assert_eq!(
            batches.stops,
            BTreeMap::from([
                (BatchStop::Upload(UploadKind::Both), 1),
                (BatchStop::Upload(UploadKind::Fallback), 1),
                (BatchStop::Observer(Barrier::SyncFull), 1),
                (BatchStop::Successor(DrawScope::LoadOnly), 1),
            ])
        );
        assert_eq!(batches.rdram_bytes, 4);
        assert_eq!(batches.hidden_bytes, 2);
    }
}
