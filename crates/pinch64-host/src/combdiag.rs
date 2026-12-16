//! TEMPORARY private diagnostic (#840 survey). Not for commit.
use std::collections::HashMap;
use std::io::Write;
use std::sync::Mutex;

#[derive(Default, Clone, Copy)]
struct State {
    cycle: u32,
    comb: (u32, u32),
    tiles: [u32; 8],
}

#[derive(Default)]
struct Obs {
    states: HashMap<usize, State>,
    bins: HashMap<(u32, u32, u32, u32, u32, u32, u32), u64>,
    captures: u64,
    draws: u64,
}

static OBS: Mutex<Option<Obs>> = Mutex::new(None);

fn texel1_raw(hi: u32, lo: u32) -> bool {
    let a1 = (hi >> 5) & 0xf;
    let c1 = hi & 0x1f;
    let b1 = (lo >> 24) & 0xf;
    let d1 = (lo >> 6) & 7;
    let aa1 = (lo >> 21) & 7;
    let ac1 = (lo >> 18) & 7;
    let ab1 = (lo >> 3) & 7;
    let ad1 = lo & 7;
    a1 == 2 || b1 == 2 || c1 == 2 || c1 == 9 || d1 == 2 || aa1 == 2 || ab1 == 2 || ac1 == 2 || ad1 == 2
}

pub fn dump() {
    let Ok(path) = std::env::var("P64_COMB_OUT") else { return };
    let guard = OBS.lock().unwrap();
    let Some(obs) = guard.as_ref() else { return };
    let mut out = String::new();
    out += &format!("total captures={} draws={}\n", obs.captures, obs.draws);
    for (&(cycle, hi, lo, op, tile, f0, f1), &n) in &obs.bins {
        out += &format!("bin {cycle} {hi:08x} {lo:08x} {op:02x} {tile} {f0} {f1} {n}\n");
    }
    let tmp = format!("{path}.tmp");
    if let Ok(mut f) = std::fs::File::create(&tmp) {
        let _ = f.write_all(out.as_bytes());
        drop(f);
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub(crate) fn observe(renderer: usize, command: &[u32]) {
    let mut guard = OBS.lock().unwrap();
    let obs = guard.get_or_insert_with(Obs::default);
    let state = obs.states.entry(renderer).or_default();
    let hi = command[0];
    let lo = command.get(1).copied().unwrap_or(0);
    let op = (hi >> 24) & 0x3f;
    match op {
        0x2f => state.cycle = (hi >> 20) & 3,
        0x3c => state.comb = (hi & 0x00ff_ffff, lo),
        0x35 => state.tiles[((lo >> 24) & 7) as usize] = ((hi >> 21) & 7) << 2 | ((hi >> 19) & 3),
        0x08..=0x0f | 0x24 | 0x25 | 0x36 => {
            let s = *state;
            let mut key = (s.cycle, s.comb.0, s.comb.1, op, 0xff, 0xff, 0xff);
            if s.cycle == 1 && op != 0x36 && texel1_raw(s.comb.0, s.comb.1) {
                let tile = if op >= 0x24 { (lo >> 24) & 7 } else { (hi >> 16) & 7 };
                key.4 = tile;
                key.5 = s.tiles[tile as usize];
                key.6 = s.tiles[((tile + 1) & 7) as usize];
            }
            *obs.bins.entry(key).or_default() += 1;
            obs.draws += 1;
        }
        _ => {}
    }
}

pub(crate) fn capture_done() {
    let periodic = {
        let mut guard = OBS.lock().unwrap();
        let Some(obs) = guard.as_mut() else { return };
        obs.captures += 1;
        obs.captures % 500 == 0
    };
    if periodic {
        dump();
    }
}
