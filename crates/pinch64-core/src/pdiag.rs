//! Local-only diagnostic sampler. Not for commit.
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub static ON: AtomicBool = AtomicBool::new(false);
static STEPS: AtomicU64 = AtomicU64::new(0);
static PCS: Mutex<Option<HashMap<(u64, u32), u64>>> = Mutex::new(None);
static MMIO: Mutex<Option<HashMap<u32, u64>>> = Mutex::new(None);
static REGS: Mutex<Option<HashMap<u64, [u64; 32]>>> = Mutex::new(None);
static MMIO_PC: Mutex<Option<HashMap<(u32, u64), u64>>> = Mutex::new(None);
static MMIO_LAST: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);
static SKIPS: Mutex<Option<HashMap<(u64, &'static str), (u64, u64)>>> = Mutex::new(None);

pub fn enable() {
    ON.store(true, Relaxed);
}

#[inline]
pub fn step(pc: u64, word: u32, gpr: &[u64; 32]) {
    if ON.load(Relaxed) && STEPS.fetch_add(1, Relaxed) % 509 == 0 {
        *PCS.lock().unwrap().get_or_insert_with(HashMap::new).entry((pc, word)).or_default() += 1;
        REGS.lock().unwrap().get_or_insert_with(HashMap::new).insert(pc, *gpr);
    }
}

pub fn top_pcs(n: usize) -> Vec<u64> {
    let g = PCS.lock().unwrap();
    let Some(m) = g.as_ref() else { return Vec::new() };
    let mut v: Vec<_> = m.iter().map(|((pc, _), n)| (*pc, *n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v.into_iter().take(n).map(|x| x.0).collect()
}

pub fn ra_of(pc: u64) -> Option<u64> {
    REGS.lock().unwrap().as_ref()?.get(&pc).map(|r| r[31])
}

pub fn mmio_value(physical: u32, value: u32) {
    if ON.load(Relaxed) {
        MMIO_LAST.lock().unwrap().get_or_insert_with(HashMap::new).insert(physical, value);
    }
}

#[inline]
pub fn mmio(physical: u32, pc: u64) {
    if ON.load(Relaxed) {
        *MMIO.lock().unwrap().get_or_insert_with(HashMap::new).entry(physical).or_default() += 1;
        *MMIO_PC.lock().unwrap().get_or_insert_with(HashMap::new).entry((physical, pc)).or_default() += 1;
    }
}

pub fn skip(pc: u64, kind: &'static str, count: u64) {
    if ON.load(Relaxed) && count != 0 {
        let mut g = SKIPS.lock().unwrap();
        let e = g.get_or_insert_with(HashMap::new).entry((pc, kind)).or_default();
        e.0 += 1;
        e.1 += count;
    }
}

fn name(p: u32) -> &'static str {
    match p {
        0x0430_0008 => "MI_INTR",
        0x0430_000c => "MI_MASK",
        0x0404_0010 => "SP_STATUS",
        0x0404_0018 => "SP_DMA_BUSY",
        0x0404_001c => "SP_SEMAPHORE",
        0x0410_000c => "DPC_STATUS",
        0x0410_0010 => "DPC_CLOCK",
        0x0410_0008 => "DPC_CURRENT",
        0x0440_0010 => "VI_CURRENT",
        0x0480_0018 => "SI_STATUS",
        0x0460_0010 => "PI_STATUS",
        0x0450_000c => "AI_STATUS",
        0x0450_0004 => "AI_LEN",
        _ => "",
    }
}

pub fn dump() {
    let steps = STEPS.load(Relaxed);
    eprintln!("p64-diag steps_in_window={steps} sample_every=509");
    if let Some(m) = PCS.lock().unwrap().as_ref() {
        let total: u64 = m.values().sum();
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        eprintln!("p64-diag samples={total} distinct={}", v.len());
        for ((pc, w), n) in v.into_iter().take(60) {
            eprintln!("p64-diag pc={:#018x} word={w:#010x} n={n} pct={:.2}", pc, *n as f64 * 100.0 / total as f64);
        }
    }
    if let Some(m) = MMIO.lock().unwrap().as_ref() {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for (p, n) in v.into_iter().take(40) {
            eprintln!("p64-diag mmio={p:#010x} {} reads={n}", name(*p));
        }
    }
    if let Some(m) = MMIO_PC.lock().unwrap().as_ref() {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for ((p, pc), n) in v.into_iter().take(30) {
            eprintln!("p64-diag mmio_pc={p:#010x} {} pc={pc:#018x} reads={n}", name(*p));
        }
    }
    if let Some(m) = MMIO_LAST.lock().unwrap().as_ref() {
        let mut v: Vec<_> = m.iter().collect();
        v.sort();
        for (p, val) in v {
            eprintln!("p64-diag mmio_last={p:#010x} {} value={val:#010x}", name(*p));
        }
    }
    let tops = top_pcs(12);
    if let Some(m) = REGS.lock().unwrap().as_ref() {
        for pc in &tops {
            if let Some(r) = m.get(pc) {
                let s: Vec<String> = r.iter().enumerate().map(|(i, x)| format!("r{i}={x:#x}")).collect();
                eprintln!("p64-diag regs pc={pc:#018x} {}", s.join(" "));
            }
        }
    }
    if let Some(m) = SKIPS.lock().unwrap().as_ref() {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
        for ((pc, k), (e, n)) in v.into_iter().take(20) {
            eprintln!("p64-diag skip kind={k} pc={pc:#018x} events={e} retired={n}");
        }
    }
}

// ---- Body Harvest additions ----
pub static FIELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Counters: 0 vi_intr raised, 1 si upload (RDRAM->PIF), 2 si read (PIF->RDRAM), 3 mi mask writes.
pub static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static SI_TXN: AtomicU64 = AtomicU64::new(0);
pub static LOOP_SNAP: AtomicBool = AtomicBool::new(false);
static MASK_LOG: AtomicU64 = AtomicU64::new(0);

pub fn field() -> u32 {
    FIELD.load(Relaxed)
}

pub fn count(i: usize) {
    COUNTS[i].fetch_add(1, Relaxed);
}

/// Log a PIF frame for the first 40 SI transactions and 6 out of every 20000.
pub fn si_frame(kind: &str, dram: u32, bytes: &[u8]) {
    let n = SI_TXN.fetch_add(1, Relaxed);
    if n < 48 || n % 20000 < 6 {
        let hex: Vec<String> = bytes.chunks(8).map(|c| c.iter().map(|b| format!("{b:02x}")).collect()).collect();
        eprintln!("p64-si txn={n} field={} kind={kind} dram={dram:#08x} {}", field(), hex.join(" "));
    }
}

pub fn mi_mask(old: u8, new: u8, word: u32) {
    count(3);
    if old != new && MASK_LOG.fetch_add(1, Relaxed) < 200 {
        eprintln!("p64-mi mask field={} write={word:#06x} {old:#04x}->{new:#04x}", field());
    }
}

pub fn loop_step(pc: u64, gpr: &[u64; 32]) {
    if (0xffff_ffff_8001_d738..=0xffff_ffff_8001_d760).contains(&pc) && LOOP_SNAP.swap(false, Relaxed) {
        let s: Vec<String> = gpr.iter().enumerate().map(|(i, x)| format!("r{i}={x:#x}")).collect();
        eprintln!("p64-loop field={} pc={pc:#x} {}", field(), s.join(" "));
    }
}
