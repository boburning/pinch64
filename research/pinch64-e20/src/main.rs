//! E20 research host (#4), contract N1: prepared guest code and OS services
//! run in the C++ runtime; Pinch64's machine is the exact RCP, with its CPU
//! parked in a bridge area above the game's memory (mechanism M1).
//!
//! Research only. One guest thread runs at a time, and the machine is only
//! touched from the thread that currently holds the guest.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

use pinch64_core::{
    CartridgeCic, CartridgeImage, ControllerState, ExecutionExit, Machine, PhysicalAddress,
    RunReport, RunRequest, VirtualAddress,
};
use pinch64_host::{
    CartridgeSession, CartridgeSnapshot, LaunchHardware, RdpDevice, RenderScale, Renderer,
};

/// Game memory the runtime and the machine share (the game is told 4 MiB).
const GAME_BYTES: usize = 4 << 20;
/// Bridge-owned area, never synced: register code, results, park loop, buffers.
const BRIDGE_CODE: u32 = 0x007F_0000;
const BRIDGE_RESULTS: u32 = 0x007F_8000;
const BRIDGE_PARK: u32 = 0x007F_C000;
pub const BRIDGE_DATA: u32 = 0x007F_D000;
const LINE: usize = 16;
const SLICE: u64 = 20_000;

/// One device-register access run by the parked CPU.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct E20Op {
    /// 0 store `value`, 1 load, 2 wait until `(word & value) == 0`.
    kind: u32,
    addr: u32,
    value: u32,
}

struct Input {
    /// (first read index, buttons, x, y), sorted.
    changes: Vec<(u64, u16, i8, i8)>,
    reads: u64,
    end: u64,
}

struct State {
    session: CartridgeSession,
    runtime: *mut u8,
    /// Last synced big-endian image of game memory.
    shadow: Vec<u8>,
    input: Input,
    vi_fields: u64,
    field_ends: u64,
    max_fields: u64,
    scanout: Option<PathBuf>,
    stats: Stats,
    /// E20_CHECK_SYNC: verify both copies at every hand-off.
    check_sync: bool,
    /// E20_TASK_CHECK=N: replay the first N RSP tasks (G1 gate).
    task_check: u64,
    task: Option<TaskCheck>,
    tasks: TaskTotals,
    tasks_started: u64,
    audio_frames: u64,
    /// Cumulative AI frames before each controller read.
    audio_at_read: Vec<u64>,
    scene_log: bool,
    scenes: Vec<String>,
}

/// One RSP task in flight under the G1 replay check.
struct TaskCheck {
    index: u64,
    /// Session state just after the task started, CPU parked.
    capture: CartridgeSnapshot,
    /// RDRAM at that point.
    start: Vec<u8>,
    /// Lines the runtime wrote while the task ran (not RCP output).
    runtime_lines: Vec<bool>,
}

#[derive(Default)]
struct TaskTotals {
    checked: u64,
    rcp_bytes: u64,
    mismatched: u64,
    runtime_lines: u64,
    worst: Option<(u64, u64)>,
}

#[derive(Default)]
struct Stats {
    to_machine_lines: u64,
    from_machine_lines: u64,
    handoffs: u64,
    reg_batches: u64,
    reg_ticks: u64,
    checked_handoffs: u64,
    /// Hand-offs at which the AI had no buffer playing, after its first.
    ai_idle: u64,
    ai_started: bool,
    /// Reads at which a starved AI was seen (the first few).
    ai_idle_reads: Vec<u64>,
}

// SAFETY: the state is only used by the one host thread that holds the guest.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap();
    f(guard.as_mut().expect("e20 state"))
}

fn ports() -> [Option<ControllerState>; 4] {
    [Some(ControllerState::default()), None, None, None]
}

impl State {
    /// Runtime word-swapped byte for big-endian offset `i`.
    fn runtime_line(&self, offset: usize) -> [u8; LINE] {
        let mut line = [0; LINE];
        for (i, word) in line.chunks_exact_mut(4).enumerate() {
            // SAFETY: offset is line-aligned and inside the runtime's
            // mapping; runtime words hold big-endian words in host order.
            let value = unsafe { (self.runtime.add(offset + 4 * i) as *const u32).read() };
            word.copy_from_slice(&value.to_be_bytes());
        }
        line
    }

    fn to_machine(&mut self) {
        // SAFETY: only the thread holding the guest touches the bitmap.
        let dirty = unsafe { &mut *std::ptr::addr_of_mut!(e20_dirty) };
        for &line in &STICKY.lock().unwrap().0 {
            dirty[line as usize] = 1;
        }
        if self.check_sync {
            // The machine changed nothing since the last sync.
            let ram = &self.session.machine().e20_rdram()[..GAME_BYTES];
            if let Some(i) = (0..GAME_BYTES).find(|&i| ram[i] != self.shadow[i]) {
                panic!("e20 check: machine byte {i:#x} changed outside a sync");
            }
            // Every line the runtime changed is marked.
            for offset in (0..GAME_BYTES).step_by(LINE) {
                if dirty[offset / LINE] == 0
                    && self.runtime_line(offset)[..] != self.shadow[offset..offset + LINE]
                {
                    panic!(
                        "e20 check: runtime line {offset:#x} changed but not marked at hand-off {}: runtime {:02x?} shadow {:02x?}",
                        self.stats.handoffs,
                        self.runtime_line(offset),
                        &self.shadow[offset..offset + LINE]
                    );
                }
            }
        }
        let mut lines = 0;
        // Eight lines per bitmap word; most words are clean.
        for chunk in 0..GAME_BYTES / LINE / 8 {
            let word = &mut dirty[chunk * 8..chunk * 8 + 8];
            if u64::from_ne_bytes((*word).try_into().unwrap()) == 0 {
                continue;
            }
            let set = *<&[u8; 8]>::try_from(&*word).unwrap();
            word.fill(0);
            for i in (0..8).filter(|&i| set[i] != 0) {
                let index = chunk * 8 + i;
                let offset = index * LINE;
                let line = self.runtime_line(offset);
                if line[..] != self.shadow[offset..offset + LINE] {
                    // Sticky-object writes reach here without the store hook.
                    // SAFETY: the guest is stopped; read-only view of the counts.
                    if unsafe { e20_code[index] } != 0 {
                        // SAFETY: as above.
                        unsafe { e20_code_store(offset as u64, LINE as u64) };
                    }
                    if let Some(task) = self.task.as_mut() {
                        task.runtime_lines[index] = true;
                    }
                    self.shadow[offset..offset + LINE].copy_from_slice(&line);
                    self.session.e20_machine_mut().e20_write_ram(offset, &line);
                    lines += 1;
                }
            }
        }
        self.stats.to_machine_lines += lines;
        self.stats.handoffs += 1;
    }

    fn from_machine(&mut self) {
        let idle = self.session.machine().e20_ai_idle();
        if !idle {
            self.stats.ai_started = true;
        } else if self.stats.ai_started {
            self.stats.ai_idle += 1;
            if self.stats.ai_idle_reads.len() < 4096 {
                self.stats.ai_idle_reads.push(self.input.reads);
            }
        }
        // Only the bytes SP DMA and published RDP output wrote (B1).
        let written = self.session.e20_machine_mut().e20_take_written();
        let ram = self.session.machine().e20_rdram();
        let mut lines = 0;
        for range in written {
            let range = range.start.min(GAME_BYTES)..range.end.min(GAME_BYTES);
            lines += (range.len() as u64).div_ceil(LINE as u64);
            // RCP writes into a used synthetic function drop it too.
            // SAFETY: the guest is stopped; read-only view of the counts.
            if !range.is_empty()
                && (range.start / LINE..=(range.end - 1) / LINE)
                    .any(|l| unsafe { e20_code[l] } != 0)
            {
                // SAFETY: as above.
                unsafe { e20_code_store(range.start as u64, range.len() as u64) };
            }
            let mut i = range.start;
            while i < range.end {
                if i % 4 == 0 && i + 4 <= range.end {
                    let word = u32::from_be_bytes(ram[i..i + 4].try_into().unwrap());
                    // SAFETY: aligned, inside the runtime's mapping.
                    unsafe { (self.runtime.add(i) as *mut u32).write(word) };
                    i += 4;
                } else {
                    // SAFETY: inside the runtime's mapping of game memory.
                    unsafe { *self.runtime.add(i ^ 3) = ram[i] };
                    i += 1;
                }
            }
            self.shadow[range.clone()].copy_from_slice(&ram[range]);
        }
        self.stats.from_machine_lines += lines;
        if self.check_sync {
            let ram = &self.session.machine().e20_rdram()[..GAME_BYTES];
            for (i, byte) in ram.iter().enumerate() {
                // SAFETY: inside the runtime's mapping of game memory.
                let r = unsafe { *self.runtime.add(i ^ 3) };
                assert!(r == *byte, "e20 check: byte {i:#x} differs after sync");
            }
            self.stats.checked_handoffs += 1;
        }
    }

    /// G1 replay check, after a machine run: if the task under check has
    /// halted, replay it from its start capture with the CPU parked and no
    /// runtime activity, to the same tick, and compare RCP-written bytes.
    fn check_task(&mut self) {
        let halted = self
            .session
            .machine()
            .e20_sp_status()
            .is_some_and(|s| s & 1 != 0);
        if !halted || self.task.is_none() {
            return;
        }
        let task = self.task.take().unwrap();
        let until = self.session.machine().observe_cpu().time.ticks();
        let n1 = self.session.machine().e20_rdram()[..GAME_BYTES].to_vec();
        let resume = self.session.snapshot().expect("snapshot");
        self.session.restore(&task.capture).expect("restore");
        self.run_machine(|m| {
            loop {
                let now = m.observe_cpu().time.ticks();
                if now >= until {
                    return Step::Done;
                }
                if let Some(step) = advance(m, until, None) {
                    return step;
                }
            }
        });
        let replay = self.session.machine().e20_rdram()[..GAME_BYTES].to_vec();
        self.session.restore(&resume).expect("restore");
        let mut rcp = 0u64;
        let mut bad = 0u64;
        let mut runtime = 0u64;
        for line in 0..GAME_BYTES / LINE {
            let range = line * LINE..(line + 1) * LINE;
            if task.runtime_lines[line] {
                runtime += 1;
                continue;
            }
            for i in range {
                if replay[i] != task.start[i] || n1[i] != task.start[i] {
                    rcp += 1;
                    if replay[i] != n1[i] {
                        bad += 1;
                    }
                }
            }
        }
        let t = &mut self.tasks;
        t.checked += 1;
        t.rcp_bytes += rcp;
        t.mismatched += bad;
        t.runtime_lines += runtime;
        if bad != 0 && t.worst.is_none_or(|(_, b)| bad > b) {
            t.worst = Some((task.index, bad));
        }
    }

    /// Run `f` inside one field request so renderer publication and
    /// scanout happen as in the ordinary loop when it returns.
    fn run_machine(&mut self, mut f: impl FnMut(&mut Machine) -> Step) {
        let mut done = false;
        let mut field_ends = 0;
        while !done {
            let field = self.session.e20_run_field_with(ports(), |m, _budget| {
                let exit = match f(m) {
                    Step::Done => {
                        done = true;
                        ExecutionExit::BudgetExhausted
                    }
                    // The session presents the finished field, or completes
                    // host RDP output, then calls again.
                    Step::Pass(exit) => {
                        if matches!(exit, ExecutionExit::EventDue { .. }) {
                            field_ends += 1;
                        }
                        exit
                    }
                };
                Some(RunReport { exit, retired: 0 })
            });
            if let pinch64_host::CartridgeField::Halted(h) = field {
                panic!("machine halted: {h:?}");
            }
        }
        self.field_ends += field_ends;
    }
}

/// What a machine closure reached.
enum Step {
    Done,
    /// An exit the session handles: a field start (`EventDue`) or pending
    /// host RDP output.
    Pass(ExecutionExit),
}

/// Advance `m` to `until`, the next field start or `stop_at`; `None` to
/// keep going.
fn advance(m: &mut Machine, until: u64, stop_at: Option<VirtualAddress>) -> Option<Step> {
    let (report, field) = m.e20_run_until(until, stop_at);
    match report.exit {
        ExecutionExit::ReachedPc => Some(Step::Done),
        ExecutionExit::EventDue { .. } if field => Some(Step::Pass(report.exit)),
        ExecutionExit::RdpOutputPending => Some(Step::Pass(report.exit)),
        ExecutionExit::EventDue { .. } | ExecutionExit::BudgetExhausted => None,
        other => panic!("parked machine stopped: {other:?}"),
    }
}

fn lui(rt: u32, v: u32) -> u32 {
    0x3C00_0000 | (rt << 16) | (v >> 16)
}
fn ori(rt: u32, v: u32) -> u32 {
    0x3400_0000 | (rt << 21) | (rt << 16) | (v & 0xFFFF)
}

/// Uncached straight-line code for `ops` ending in a self-branch, and the
/// number of loads.
fn reg_code(ops: &[E20Op]) -> (Vec<u32>, usize) {
    let mut code = Vec::new();
    let mut loads = 0u32;
    for op in ops {
        code.extend([lui(9, op.addr), ori(9, op.addr)]);
        match op.kind {
            0 => code.extend([lui(8, op.value), ori(8, op.value), 0xAD28_0000]),
            1 => {
                let slot = 0xA000_0000 | (BRIDGE_RESULTS + 4 * loads);
                code.extend([0x8D28_0000, lui(10, slot), ori(10, slot), 0xAD48_0000]);
                loads += 1;
            }
            2 => {
                code.extend([lui(10, op.value), ori(10, op.value)]);
                // loop: lw t0,0(t1); and t0,t0,t2; bne t0,zero,loop; nop
                code.extend([0x8D28_0000, 0x010A_4024, 0x1500_FFFD, 0]);
            }
            other => panic!("unknown e20 op {other}"),
        }
    }
    code.extend([0x1000_FFFF, 0]);
    (code, loads as usize)
}

fn park(m: &mut Machine) {
    assert!(m.e20_store_words(PhysicalAddress(BRIDGE_PARK), &[0x1000_FFFF, 0]));
    m.e20_park(VirtualAddress(
        0xFFFF_FFFF_8000_0000 | u64::from(BRIDGE_PARK),
    ));
}

/// Run register accesses on the parked CPU after syncing game memory to the
/// machine, then sync back.
///
/// # Safety
/// `ops` holds `n` entries and `out` room for every load.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn e20_regs(ops: *const E20Op, n: usize, out: *mut u32) {
    // SAFETY: the caller passes `n` valid entries.
    let ops = unsafe { std::slice::from_raw_parts(ops, n) };
    with_state(|s| {
        s.to_machine();
        let (code, loads) = reg_code(ops);
        let end = VirtualAddress(
            0xFFFF_FFFF_A000_0000 | u64::from(BRIDGE_CODE + 4 * (code.len() as u32 - 2)),
        );
        {
            let m = s.session.e20_machine_mut();
            assert!(m.e20_store_words(PhysicalAddress(BRIDGE_CODE), &code));
            m.e20_park(VirtualAddress(
                0xFFFF_FFFF_A000_0000 | u64::from(BRIDGE_CODE),
            ));
        }
        let t0 = s.session.machine().observe_cpu().time.ticks();
        s.run_machine(|m| {
            loop {
                let now = m.observe_cpu().time.ticks();
                if let Some(step) = advance(m, now + SLICE, Some(end)) {
                    return step;
                }
            }
        });
        s.check_task();
        s.stats.reg_batches += 1;
        s.stats.reg_ticks += s.session.machine().observe_cpu().time.ticks() - t0;
        park(s.session.e20_machine_mut());
        let ram = s.session.machine().e20_rdram();
        for i in 0..loads {
            let a = BRIDGE_RESULTS as usize + 4 * i;
            let word = u32::from_be_bytes(ram[a..a + 4].try_into().unwrap());
            // SAFETY: the caller sized `out` for every load.
            unsafe { *out.add(i) = word };
        }
        s.from_machine();
    });
}

/// The runtime started an RSP task (its start batch has run): capture it for
/// the G1 replay check.
#[unsafe(no_mangle)]
pub extern "C" fn e20_task_started() {
    with_state(|s| {
        let index = s.tasks_started;
        s.tasks_started += 1;
        if index >= s.task_check {
            return;
        }
        assert!(
            s.task.is_none(),
            "e20: task {index} started before the last halted"
        );
        s.task = Some(TaskCheck {
            index,
            capture: s.session.snapshot().expect("snapshot"),
            start: s.session.machine().e20_rdram()[..GAME_BYTES].to_vec(),
            runtime_lines: vec![false; GAME_BYTES / LINE],
        });
    });
}

/// Store big-endian words into the bridge data area (not game memory).
///
/// # Safety
/// `words` holds `n` entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn e20_store_bridge(offset: u32, words: *const u32, n: usize) -> u32 {
    // SAFETY: the caller passes `n` valid words.
    let words = unsafe { std::slice::from_raw_parts(words, n) };
    let address = BRIDGE_DATA + offset;
    assert!(offset as usize + 4 * n <= 0x3000);
    with_state(|s| {
        assert!(
            s.session
                .e20_machine_mut()
                .e20_store_words(PhysicalAddress(address), words)
        );
    });
    address
}

/// Guest COP0 Count: half the CPU clock of the machine.
#[unsafe(no_mangle)]
pub extern "C" fn e20_count() -> u64 {
    with_state(|s| s.session.machine().observe_cpu().time.ticks() / 2)
}

/// Advance the machine with the CPU parked until an RCP interrupt in
/// `mask` is pending or the Count deadline passes. Returns pending MI bits
/// (0 when the deadline was reached first).
#[unsafe(no_mangle)]
pub extern "C" fn e20_wait_event(mask: u32, deadline: u64, has_deadline: u32) -> u32 {
    with_state(|s| {
        s.to_machine();
        let mut bits = 0u32;
        let mut start = None;
        s.run_machine(|m| {
            loop {
                let started = *start.get_or_insert(m.observe_cpu().time.ticks());
                let pending = u32::from(m.e20_mi_intr()) & mask;
                if pending != 0 {
                    bits = pending;
                    return Step::Done;
                }
                let now = m.observe_cpu().time.ticks();
                // No event or timer for ten guest seconds: the host lost one.
                assert!(
                    has_deadline != 0 || now - started < 10 * 93_750_000,
                    "e20: no RCP event for 10 s at tick {now} (mask {mask:#x})"
                );
                if has_deadline != 0 && now / 2 >= deadline {
                    return Step::Done;
                }
                let mut at = now + SLICE;
                if has_deadline != 0 {
                    at = at.min(deadline * 2);
                }
                if let Some(step) = advance(m, at.max(now + 1), None) {
                    return step;
                }
            }
        });
        s.check_task();
        s.from_machine();
        bits
    })
}

/// Controller state for the game's next read (poll-input-v1 semantics: one
/// change applies from its read index on).
#[unsafe(no_mangle)]
pub extern "C" fn e20_next_input(buttons: *mut u16, x: *mut i8, y: *mut i8) -> u32 {
    // E20_STOP_AT_READ=N: end the run just before read N (route windows).
    let stop = std::env::var("E20_STOP_AT_READ")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());
    if stop.is_some_and(|n| with_state(|s| s.input.reads) >= n) {
        finish();
    }
    with_state(|s| {
        let read = s.input.reads;
        s.input.reads += 1;
        // AI frames produced before this read (G1 AI check).
        let batches = s.session.take_audio();
        let frames: usize = batches.iter().map(|b| b.samples.len()).sum();
        if let Some(path) = std::env::var_os("E20_PCM_OUT") {
            use std::io::Write as _;
            let bytes: Vec<u8> = batches
                .iter()
                .flat_map(|b| {
                    b.samples
                        .as_flattened()
                        .iter()
                        .flat_map(|v| v.to_be_bytes())
                })
                .collect();
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(&bytes))
                .expect("E20_PCM_OUT");
        }
        s.audio_frames += frames as u64;
        s.audio_at_read.push(s.audio_frames);
        // E20_DUMP_AT_READ=R: the latest presented scanout at read R.
        if std::env::var("E20_DUMP_AT_READ")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            == Some(read)
            && let Some(path) = s.scanout.clone()
        {
            write_scanout(s, format!("{}.read{read}", path.display()));
        }
        // E20_SCENE_LOG: digest of the latest presented scanout at each read.
        if s.scene_log
            && let Some(frame) = s.session.frame()
        {
            use sha2::Digest as _;
            let mut hash = sha2::Sha256::new();
            for px in &frame.rgba {
                hash.update(&px[..3]);
            }
            s.scenes
                .push(hash.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        let mut state = (0u16, 0i8, 0i8);
        for &(at, b, sx, sy) in &s.input.changes {
            if at <= read {
                state = (b, sx, sy);
            }
        }
        // SAFETY: the caller passes valid out pointers.
        unsafe {
            *buttons = state.0;
            *x = state.1;
            *y = state.2;
        }
        u32::from(read < s.input.end)
    })
}

/// Called by the runtime at each VI interrupt: count fields and stop at the
/// requested number with a report.
#[unsafe(no_mangle)]
pub extern "C" fn e20_vi_field() {
    let stop = with_state(|s| {
        s.vi_fields += 1;
        // E20_DUMP_EVERY=N: also keep a numbered scanout every N fields.
        if let (Some(every), Some(path)) = (dump_every(), &s.scanout)
            && s.vi_fields % every == 0
        {
            write_scanout(s, &format!("{}.{:05}", path.display(), s.vi_fields));
        }
        s.vi_fields >= s.max_fields
    });
    if stop {
        finish();
    }
}

fn dump_every() -> Option<u64> {
    std::env::var("E20_DUMP_EVERY")
        .ok()?
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

/// The latest presented scanout as a binary PPM.
fn write_scanout(s: &State, path: impl AsRef<std::path::Path>) {
    if let Some(frame) = s.session.frame() {
        let mut ppm = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
        for px in &frame.rgba {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(path, ppm).expect("scanout");
    }
}

fn finish() -> ! {
    with_state(|s| {
        if let Some(path) = s.scanout.clone() {
            write_scanout(s, &path);
        }
        let st = &s.stats;
        println!(
            "{{\"fields\":{},\"reads\":{},\"handoffs\":{},\"to_machine_lines\":{},\"from_machine_lines\":{},\"reg_batches\":{},\"reg_ticks\":{},\"machine_ticks\":{}}}",
            s.vi_fields,
            s.input.reads,
            st.handoffs,
            st.to_machine_lines,
            st.from_machine_lines,
            st.reg_batches,
            st.reg_ticks,
            s.session.machine().observe_cpu().time.ticks()
        );
        {
            use sha2::Digest as _;
            let save = save_buffer();
            eprintln!(
                "e20 save: eeprom final_sha256 {}",
                sha2::Sha256::digest(&*save)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            if let Some(path) = std::env::var_os("E20_SAVE_OUT") {
                std::fs::write(path, &*save).expect("E20_SAVE_OUT");
            }
        }
        eprintln!(
            "e20 audio: frames {} starved_handoffs {} first_starved_reads {:?}",
            s.audio_frames, st.ai_idle, st.ai_idle_reads
        );
        // SAFETY: the guest has stopped; writes E20_LEARN if set.
        unsafe { e20_learn_write() };
        // SAFETY: as above; prints the synthetic image counts if one is used.
        unsafe { e20_synthetic_report() };
        if let Ok(path) = std::env::var("E20_INTERP_CALLS") {
            let path = std::ffi::CString::new(path).expect("E20_INTERP_CALLS");
            // SAFETY: a valid C string; the guest has stopped.
            unsafe { e20_interp_write_calls(path.as_ptr()) };
        }
        // SAFETY: read after the guest stopped.
        let i = unsafe { e20_interp_counts };
        eprintln!(
            "e20 interp: entries {} instructions {} prepared_calls {}",
            i[0], i[1], i[2]
        );
        // SAFETY: read after the guest stopped.
        let c = unsafe { e20_counts };
        eprintln!(
            "e20: tasks {} sp {} dp {} ai {} vi {} field_ends {}",
            c[0], c[1], c[2], c[3], c[4], s.field_ends
        );
        let t = &s.tasks;
        if s.task_check != 0 {
            eprintln!(
                "e20 task check: checked {} rcp_bytes {} mismatched {} runtime_lines_excluded {} worst {:?}",
                t.checked, t.rcp_bytes, t.mismatched, t.runtime_lines, t.worst
            );
        }
        if let Ok(path) = std::env::var("E20_SCENE_LOG") {
            std::fs::write(path, s.scenes.join("\n")).expect("scene log");
        }
        if let Ok(path) = std::env::var("E20_AUDIO_LOG") {
            let text: String = s.audio_at_read.iter().map(|f| format!("{f}\n")).collect();
            std::fs::write(path, text).expect("audio log");
        }
        if s.check_sync {
            eprintln!(
                "e20 sync check: {} hand-offs, 0 differences",
                s.stats.checked_handoffs
            );
        }
    });
    // Guest threads still hold their host threads; leave without unwinding
    // or running destructors for them.
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
    // SAFETY: _exit only ends the process.
    unsafe { _exit(0) }
}

/// One byte per 16-byte line of the first 8 MiB, set by the runtime's
/// stores (generated code and service accessors).
#[unsafe(no_mangle)]
pub static mut e20_dirty: [u8; 1 << 19] = [0; 1 << 19];

/// Lines of objects that services hold pointers to; compared at every
/// hand-off, never cleared.
static STICKY: Mutex<(Vec<u32>, Vec<bool>)> = Mutex::new((Vec::new(), Vec::new()));

#[unsafe(no_mangle)]
pub extern "C" fn e20_sticky(offset: u64, size: u64) {
    if offset >= GAME_BYTES as u64 || size > GAME_BYTES as u64 - offset {
        // SAFETY: plain call into the runtime's alias translation.
        unsafe { e20_dirty_far(offset) };
        return;
    }
    let mut sticky = STICKY.lock().unwrap();
    let (lines, seen) = &mut *sticky;
    if seen.is_empty() {
        seen.resize(GAME_BYTES / LINE, false);
    }
    let last = (offset + size.max(1) - 1) / LINE as u64;
    for line in offset / LINE as u64..=last {
        if !std::mem::replace(&mut seen[line as usize], true) {
            lines.push(line as u32);
        }
    }
}

unsafe extern "C" {
    fn _exit(status: i32) -> !;
    fn e20_dirty_far(offset: u64);
    static e20_counts: [u64; 5];
    static e20_interp_counts: [u64; 3];
    fn e20_interp_write_calls(path: *const std::ffi::c_char);
    fn e20_learn_write();
    fn e20_synthetic_report();
    /// Used synthetic functions covering each 16-byte line.
    static e20_code: [u8; 1 << 19];
    fn e20_code_store(offset: u64, size: u64);
}

unsafe extern "C" {
    /// The C++ runtime: maps game memory, calls `e20_attach`, runs the game.
    fn e20_runtime_main(rom: *const u8, rom_len: usize, mem_size: u32, entry: u32) -> i32;
    /// The runtime's save buffer (one persistence owner), allocated on the
    /// first call and kept by later calls of the same size.
    fn e20_save_buffer(size: usize) -> *mut u8;
}

const EEPROM_BYTES: usize = 512;

fn save_buffer() -> &'static mut [u8] {
    // SAFETY: the buffer lives as long as the runtime and keeps its size;
    // the host touches it only before entry and after the guest stopped.
    unsafe { std::slice::from_raw_parts_mut(e20_save_buffer(EEPROM_BYTES), EEPROM_BYTES) }
}

/// Before entry: an erased 4 Kbit EEPROM as Pinch64 boots it (0xFF), or the
/// bytes of `E20_SAVE_IN`, in Pinch64's save layout.
fn load_save() {
    let save = save_buffer();
    match std::env::var_os("E20_SAVE_IN") {
        Some(path) => {
            let bytes = std::fs::read(&path).expect("E20_SAVE_IN");
            assert_eq!(
                bytes.len(),
                EEPROM_BYTES,
                "E20_SAVE_IN must be a 4 Kbit EEPROM"
            );
            save.copy_from_slice(&bytes);
        }
        None => save.fill(0xFF),
    }
}

/// Called by the runtime once its memory is mapped: copy the machine's
/// post-IPL3 game memory into it.
#[unsafe(no_mangle)]
pub extern "C" fn e20_attach(runtime: *mut c_void) {
    with_state(|s| {
        s.runtime = runtime.cast();
        let ram = s.session.machine().e20_rdram()[..GAME_BYTES].to_vec();
        for (i, b) in ram.iter().enumerate() {
            // SAFETY: inside the runtime's mapping of game memory.
            unsafe { *s.runtime.add(i ^ 3) = *b };
        }
        s.shadow = ram;
    });
}

fn parse_poll(text: &str) -> Input {
    let mut changes = Vec::new();
    let mut end = u64::MAX;
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            ["end", n] => end = n.parse().unwrap(),
            [n, b, x, y] if n.chars().all(|c| c.is_ascii_digit()) => changes.push((
                n.parse().unwrap(),
                u16::from_str_radix(b.trim_start_matches("0x"), 16).unwrap(),
                x.parse().unwrap(),
                y.parse().unwrap(),
            )),
            _ => {}
        }
    }
    Input {
        changes,
        reads: 0,
        end,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: pinch64-e20 IMAGE POLL_SCRIPT FIELDS [SCANOUT.ppm]");
        std::process::exit(2);
    }
    let image = std::fs::read(&args[1]).expect("image");
    let input = parse_poll(&std::fs::read_to_string(&args[2]).expect("poll script"));
    let max_fields: u64 = args[3].parse().unwrap();
    // IPL3 jumps to the header entry, 1 MiB lower for the 6103 family
    // (n64brew CIC-NUS). Post-freeze change 1 of the BK transfer: the frozen
    // code added the offset.
    let header_entry = u32::from_be_bytes(image[8..12].try_into().unwrap());
    let cic = CartridgeImage::from_bytes(image.clone())
        .ok()
        .and_then(|c| CartridgeCic::identify(&c));
    let entry = if cic == Some(CartridgeCic::Nus6103) {
        header_entry - 0x10_0000
    } else {
        header_entry
    };
    let hardware = LaunchHardware {
        expansion_pak: true,
        ..Default::default()
    };
    let mut session =
        CartridgeSession::boot_with_hardware(image.clone(), None, hardware).expect("boot");
    session.set_native_rsp(true);
    let renderer = Renderer::scaled(RdpDevice::Own, true, RenderScale::Native).expect("renderer");
    assert!(session.attach_renderer(renderer));

    // Ordinary boot through IPL3 to the game's entry point, then park.
    let entry_pc = VirtualAddress(0xFFFF_FFFF_0000_0000 | u64::from(entry));
    let mut reached = false;
    while !reached {
        session.e20_run_field_with(ports(), |m, budget| {
            let r = m.run(RunRequest {
                stop_at: Some(entry_pc),
                instruction_budget: budget,
                event_at: m.e20_next_field(),
            });
            reached = matches!(r.exit, ExecutionExit::ReachedPc);
            Some(if reached {
                RunReport {
                    exit: ExecutionExit::BudgetExhausted,
                    retired: r.retired,
                }
            } else {
                r
            })
        });
    }
    eprintln!(
        "e20: reached entry {entry:#x} at tick {}",
        session.machine().observe_cpu().time.ticks()
    );
    park(session.e20_machine_mut());
    *STATE.lock().unwrap() = Some(State {
        session,
        runtime: std::ptr::null_mut(),
        shadow: Vec::new(),
        input,
        vi_fields: 0,
        field_ends: 0,
        max_fields,
        scanout: args.get(4).map(PathBuf::from),
        stats: Stats::default(),
        check_sync: std::env::var_os("E20_CHECK_SYNC").is_some(),
        task_check: std::env::var("E20_TASK_CHECK")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        task: None,
        tasks: TaskTotals::default(),
        tasks_started: 0,
        audio_frames: 0,
        audio_at_read: Vec::new(),
        scene_log: std::env::var_os("E20_SCENE_LOG").is_some(),
        scenes: Vec::new(),
    });
    // MI mask: SP, AI, VI, DP (SI and PI belong to the runtime).
    let ops = [E20Op {
        kind: 0,
        addr: 0xA430_000C,
        value: 0x08A2,
    }];
    let mut none = [0u32; 0];
    // The runtime is not attached yet: sync is a no-op on an empty image.
    with_state(|s| s.shadow = s.session.machine().e20_rdram()[..GAME_BYTES].to_vec());
    let dummy = vec![0u8; 0];
    let _ = dummy;
    // Use a temporary runtime pointer view onto the shadow for the first batch.
    let mut scratch = vec![0u8; GAME_BYTES];
    with_state(|s| {
        for i in 0..GAME_BYTES {
            scratch[i ^ 3] = s.shadow[i];
        }
        s.runtime = scratch.as_mut_ptr();
    });
    // SAFETY: one op, no loads.
    unsafe { e20_regs(ops.as_ptr(), ops.len(), none.as_mut_ptr()) };
    with_state(|s| s.runtime = std::ptr::null_mut());
    drop(scratch);

    // SAFETY: the runtime copies the image before returning or exits.
    load_save();
    let code = unsafe { e20_runtime_main(image.as_ptr(), image.len(), 4 << 20, entry) };
    eprintln!("e20: runtime returned {code}");
    finish();
}
